//! The command specifications — the single source of truth.
//!
//! Each [`CommandSpec`] defines one command row. Handlers are not implemented
//! here; this crate is the spec layer only. Implementation happens in the
//! crates that consume this registry.
//!
//! Categories:
//! - Session: session lifecycle (start, resume, list, status, stop)
//! - Vault: temporal vault (init, status, remember, recall, asof, history, contradictions)
//! - Kg: code graph (index, status, impact, search)
//! - Mcp: MCP server and clients (serve, doctor, add, call, selftest)
//! - Diagnostics: doctor
//! - Cloud: cloud spine (login, logout, status, sync, profile, billing)
//! - Config: configuration (get, set, list)
//! - Completion: shell completions (install, show)

use crate::registry::RegistryBuilder;
use crate::spec::{
    AuthLevel, CommandSpec, DangerLevel, OverlayType, ParamSpec, ParamType, SlashSpec,
};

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
                    ParamSpec::integer_opt("interval", "Seconds between polls for web-queued changes", 5),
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
                description: "Keep applying web-queued MCP changes as they arrive (Ctrl+C stops)"
                    .into(),
                long_description: None,
                params: vec![
                    ParamSpec::integer_opt("interval", "Seconds between polls", 5),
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
                examples: vec!["mcp token".into()],
            },
            handler: "mcp_token".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.add".into(), "mcp.connect".into()],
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

    builder = builder
        .command(CommandSpec {
            id: "proof-tours".into(),
            cli_path: vec!["proof-tours".into()],
            slash: SlashSpec {
                name: "proof-tours".into(),
                palette: None,
                description: "Score community proof tours: only unaided reruns count".into(),
                long_description: Some(
                    "One JSON object: {\"tours\": [{\"steps\": [...], \"aide\": false}]}, \
                     or one flat tour. A step is a rerun when its label leads with \
                     `rerun:`; aided reruns are reported in their own field and stay \
                     in the denominator. Writes nothing."
                        .into(),
                ),
                params: vec![
                    ParamSpec::json(
                        "input",
                        "JSON object: tours array, or one flat tour {steps, aide}",
                    )
                    .positional(0),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["proof".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "proof-tours '{\"tours\":[{\"steps\":[\"rerun: build\"],\"aide\":false}]}'"
                        .into(),
                ],
            },
            handler: "proof_tours".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["proof-tours".into(), "proof".into()],
            related: vec!["evidence-room".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "evidence-room".into(),
            cli_path: vec!["evidence-room".into()],
            slash: SlashSpec {
                name: "evidence-room".into(),
                palette: None,
                description: "Resolve buyer evidence claims; demote unresolved or expired ones"
                    .into(),
                long_description: Some(
                    "One JSON object: {\"now_ms\": ..., \"claims\": [{\"id\": ..., \
                     \"artefact\": ..., \"expires_at_ms\": ...}]}. Each claim resolves to \
                     its artefact or is demoted with a stable reason code; a demoted \
                     claim keeps its id, artefact slot and deadline. Writes nothing."
                        .into(),
                ),
                params: vec![ParamSpec::json(
                    "input",
                    "JSON object: now_ms plus a claims array of {id, artefact, expires_at_ms}",
                )
                .positional(0)],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["evidence".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "evidence-room '{\"now_ms\":1800000000000,\"claims\":[{\"id\":\"claim-7\",\"artefact\":\"artefact:sha256:aaa\",\"expires_at_ms\":1800000060000}]}'"
                        .into(),
                ],
            },
            handler: "evidence_room".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["evidence-room".into(), "evidence".into()],
            related: vec!["proof-tours".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "overnight-shifts".into(),
            cli_path: vec!["overnight-shifts".into()],
            slash: SlashSpec {
                name: "overnight-shifts".into(),
                palette: None,
                description: "Decide an overnight shift from its morning brief JSON".into(),
                long_description: Some(
                    "One JSON object: action shift (optional brief; no brief means no \
                     action) or action merge (a src string; always refused, because \
                     there are zero overnight merges). Writes nothing."
                        .into(),
                ),
                params: vec![ParamSpec {
                    required: true,
                    positional: true,
                    position: Some(0),
                    ..ParamSpec::json_opt(
                        "input",
                        "JSON object with action (shift or merge) plus brief or src",
                    )
                }],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["overnight-shifts".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "overnight-shifts '{\"action\":\"shift\",\"brief\":\"shelf candidate patches for morning review\"}'"
                        .into(),
                ],
            },
            handler: "overnight_shifts".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["overnight-shifts".into()],
            related: vec![],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "rehearsals".into(),
            cli_path: vec!["rehearsals".into()],
            slash: SlashSpec {
                name: "rehearsals".into(),
                palette: None,
                description: "Predict and replay a simulated incident rehearsal from JSON".into(),
                long_description: Some(
                    "One JSON object: an incident bundle string to predict and replay, \
                     or a whole mn-rehearsals/1 receipt to replay as-is. Below the \
                     evidence bar the rehearsal is report-only and never executed. \
                     Writes nothing and touches no live system."
                        .into(),
                ),
                params: vec![ParamSpec {
                    required: true,
                    positional: true,
                    position: Some(0),
                    ..ParamSpec::json_opt(
                        "input",
                        "JSON object with an incident bundle string, or a prediction receipt",
                    )
                }],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["rehearsals".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "rehearsals '{\"incident\":\"incident: checkout-latency\\nexpect: contained\\nsignal: retry-budget observed\\nsignal: rollback-ready observed\\nsignal: oncall-ack observed\"}'"
                        .into(),
                ],
            },
            handler: "rehearsals".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["rehearsals".into()],
            related: vec![],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "temporal-distill".into(),
            cli_path: vec!["temporal-distill".into()],
            slash: SlashSpec {
                name: "temporal-distill".into(),
                palette: None,
                description: "Distill one bi-temporal assertion into its canonical statement"
                    .into(),
                long_description: Some(
                    "One JSON object holding an assertion {valid_ms, known_ms, text} \
                     (flat or nested under assert), plus an optional raw answer. \
                     Returns the canonical believed(V,K) statement and, when raw \
                     is supplied, whether the raw answer is equivalent to it. \
                     Both clocks are compared exactly; nothing is written."
                        .into(),
                ),
                params: vec![ParamSpec {
                    positional: true,
                    position: Some(0),
                    ..ParamSpec::json(
                        "input",
                        "JSON object with valid_ms, known_ms and text, plus optional raw",
                    )
                }],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["temporal-distill".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "temporal-distill '{\"valid_ms\":1735689600123,\"known_ms\":1735689742987,\"text\":\"svc listens on 8080\"}'"
                        .into(),
                ],
            },
            handler: "temporal_distill".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["temporal-distill".into()],
            related: vec![],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "tool-chaos".into(),
            cli_path: vec!["tool-chaos".into()],
            slash: SlashSpec {
                name: "tool-chaos".into(),
                palette: None,
                description: "Inject named tool faults and name any governance invariant breach"
                    .into(),
                long_description: Some(
                    "One JSON value naming the fault kinds to inject: a kind string, \
                     a faults array of strings (numbered fault kinds, descriptive aliases, or a \
                     -bypass variant modelling an absent guard), or a bare array \
                     of kind strings. Returns the containment receipt naming every \
                     breach. No tool, model or network is involved."
                        .into(),
                ),
                params: vec![ParamSpec {
                    positional: true,
                    position: Some(0),
                    ..ParamSpec::json(
                        "input",
                        "JSON object with a kind string or a faults array of fault kinds",
                    )
                }],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["tool-chaos".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["tool-chaos '{\"faults\":[\"F1\",\"F4-bypass\"]}'".into()],
            },
            handler: "tool_chaos".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["tool-chaos".into()],
            related: vec![],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "bitemporal-proof".into(),
            cli_path: vec!["bitemporal-proof".into()],
            slash: SlashSpec {
                name: "bitemporal-proof".into(),
                palette: None,
                description: "Seal or verify a bi-temporal proof pack from one JSON argument".into(),
                long_description: Some(
                    "An assertion object {valid_ms, known_ms, claim} is sealed into a \
                     canonical proof pack authenticated with HMAC-SHA256 under the shared \
                     secret; a pack carrying a tag field is verified offline instead and \
                     only the verdict is returned. The secret comes from --secret or \
                     $MEMNOTH_PROOF_SECRET and is never printed."
                        .into(),
                ),
                params: vec![
                    ParamSpec {
                        positional: true,
                        position: Some(0),
                        ..ParamSpec::json(
                            "assertion",
                            "Assertion JSON to seal, or proof-pack JSON (with tag) to verify",
                        )
                    },
                    ParamSpec::string_opt(
                        "secret",
                        "Shared secret for HMAC-SHA256 (or $MEMNOTH_PROOF_SECRET)",
                        "",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["bitemporal-proof".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "bitemporal-proof '{\"valid_ms\":1,\"known_ms\":2,\"claim\":\"…\"}' --secret <SECRET>"
                        .into(),
                ],
            },
            handler: "bitemporal_proof".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["bitemporal-proof".into()],
            related: vec!["pack-passport".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "pack-passport".into(),
            cli_path: vec!["pack-passport".into()],
            slash: SlashSpec {
                name: "pack-passport".into(),
                palette: None,
                description: "Run the pack passport exit drill over one JSON argument".into(),
                long_description: Some(
                    "Reads a pack passport {pack, grants} and an optional cancelled flag, \
                     then returns the exit-drill receipt: every issued grant is named as \
                     surviving or revoked, with counts that always close."
                        .into(),
                ),
                params: vec![ParamSpec {
                    positional: true,
                    position: Some(0),
                    ..ParamSpec::json(
                        "passport",
                        "Passport JSON: nested under passport or flat, plus optional cancelled flag",
                    )
                }],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["pack-passport".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "pack-passport '{\"pack\":\"release\",\"grants\":[\"rules.core\"],\"cancelled\":true}'"
                        .into(),
                ],
            },
            handler: "pack_passport".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["pack-passport".into()],
            related: vec!["bitemporal-proof".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "market-maker".into(),
            cli_path: vec!["market-maker".into()],
            slash: SlashSpec {
                name: "market-maker".into(),
                palette: None,
                description: "Decide MCP market maker viability from an external pack set".into(),
                long_description: Some(
                    "Counts the external packs in the JSON argument and returns a \
                     receipt: ten or more packs are live, fewer are killed with the \
                     named reason insufficient_external_packs. Weights never change \
                     the decision. Writes nothing."
                        .into(),
                ),
                params: vec![ParamSpec::json_opt(
                    "input",
                    "JSON with a packs array of [name, weight] pairs or {name, weight} objects",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["market-maker".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "market-maker '{\"packs\":[[\"external/a\",1],[\"external/b\",2]]}'".into(),
                ],
            },
            handler: "market_maker".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["market-maker".into()],
            related: vec![],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "fleet-kernel".into(),
            cli_path: vec!["fleet-kernel".into()],
            slash: SlashSpec {
                name: "fleet-kernel".into(),
                palette: None,
                description: "Fleet kernel: integrate a worker only after verification".into(),
                long_description: Some(
                    "Names the spawn receipt for the spec in the JSON argument and \
                     integrates the worker only when verified is true and the id is \
                     a named spawn receipt. An unverified worker is refused. \
                     Writes nothing."
                        .into(),
                ),
                params: vec![ParamSpec::json_opt(
                    "input",
                    "JSON object with a non-blank spec string and a boolean verified",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["fleet-kernel".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["fleet-kernel '{\"spec\":\"worker-1\",\"verified\":true}'".into()],
            },
            handler: "fleet_kernel".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["fleet-kernel".into()],
            related: vec![],
        })
        .unwrap();

    // Bounded, I/O-free receipt cores for approval tiers, OAuth grants,
    // hooks and profile caps. Hidden because they are proof surfaces, not
    // daily verbs.
    builder = builder
        .command(CommandSpec {
            id: "approval-tiers-core".into(),
            cli_path: vec!["approval-tiers-core".into()],
            slash: SlashSpec {
                name: "approval-tiers-core".into(),
                palette: None,
                description: "Resolve one governed approval tier across every surface".into(),
                long_description: Some(
                    "Reads one caller-supplied defaults table and resolves a T0..T3 tier to one \
                     verdict (deny/allow/ask/gated) on every named surface. An undeclared tier \
                     has no verdict; a drifted word is a named refusal. Writes nothing."
                        .into(),
                ),
                params: vec![ParamSpec::json_opt(
                    "input",
                    "JSON object with a tier, optional defaults and optional surfaces",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["approval-tiers-core".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "approval-tiers-core '{\"tier\":\"T2\",\"defaults\":{\"T2\":\"ask\"}}'".into(),
                ],
            },
            handler: "approval_tiers_core".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["approval-tiers-core".into()],
            related: vec![],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "oauth-grant-core".into(),
            cli_path: vec!["oauth-grant-core".into()],
            slash: SlashSpec {
                name: "oauth-grant-core".into(),
                palette: None,
                description: "Receipt one OAuth grant custody action (digest-only)".into(),
                long_description: Some(
                    "Enrol, refresh, step_up or inspect one grant. Only a digest is held; refresh \
                     replaces it and increments a count, step_up raises a flag, and no secret is \
                     accepted, emitted or persisted by this core. Writes nothing."
                        .into(),
                ),
                params: vec![ParamSpec::json_opt(
                    "input",
                    "JSON object with an action, digest-only id/hash and caller-held state",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["oauth-grant-core".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["oauth-grant-core '{\"action\":\"inspect\"}'".into()],
            },
            handler: "oauth_grant_core".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["oauth-grant-core".into()],
            related: vec![],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "hook-scrub-core".into(),
            cli_path: vec!["hook-scrub-core".into()],
            slash: SlashSpec {
                name: "hook-scrub-core".into(),
                palette: None,
                description: "Verify one hardened hook request without executing it".into(),
                long_description: Some(
                    "Checks a scrubbed environment against an allowlist, requires a positive \
                     timeout, and compares the payload digest with the caller's hash. No process \
                     is started: executed is always false and tree-kill is stated as an obligation."
                        .into(),
                ),
                params: vec![ParamSpec::json_opt(
                    "input",
                    "JSON object with timeout_ms, env, payload and expected hash",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["hook-scrub-core".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["hook-scrub-core '{\"timeout_ms\":1000}'".into()],
            },
            handler: "hook_scrub_core".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["hook-scrub-core".into()],
            related: vec![],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "profile-caps-core".into(),
            cli_path: vec!["profile-caps-core".into()],
            slash: SlashSpec {
                name: "profile-caps-core".into(),
                palette: None,
                description: "Resolve one model profile with bounded capability caps".into(),
                long_description: Some(
                    "Matches a model exactly against a caller-supplied profile list. An unknown, \
                     blank or duplicated model is a named refusal; offers above a declared cap are \
                     clamped and named. Price labels are relayed, never computed. Writes nothing."
                        .into(),
                ),
                params: vec![ParamSpec::json_opt(
                    "input",
                    "JSON object with a model, profiles array and optional offered caps",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["profile-caps-core".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "profile-caps-core '{\"model\":\"m1\",\"profiles\":[{\"model\":\"m1\"}]}'"
                        .into(),
                ],
            },
            handler: "profile_caps_core".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["profile-caps-core".into()],
            related: vec![],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "audit-export".into(),
            cli_path: vec!["audit-export".into()],
            slash: SlashSpec {
                name: "audit-export".into(),
                palette: Some("audit-export <JSON>".into()),
                description: "Wrap audit events in an anchored local-first export envelope".into(),
                long_description: Some(
                    "Reads a JSON array of audit events (or an object with an `events` \
                     array), folds them into a chain hash, and returns the export \
                     envelope: schema, honest event count, chain hash, the events, \
                     and a digest anchoring all four. Writes nothing."
                        .into(),
                ),
                params: vec![ParamSpec::json_opt(
                    "input",
                    "JSON array of audit events, or an object with an `events` array",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["audit-export".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["audit-export '[{\"seq\":1,\"action\":\"vault.revoke\"}]'".into()],
            },
            handler: "audit_export_signed".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["audit-export".into(), "audit".into()],
            related: vec!["audit.export".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "ambient-consent".into(),
            cli_path: vec!["ambient-consent".into()],
            slash: SlashSpec {
                name: "ambient-consent".into(),
                palette: Some("ambient-consent <JSON>".into()),
                description: "Content-free ambient consent receipt: capture, check, revoke or list"
                    .into(),
                long_description: Some(
                    "Reads one JSON object with `action` (capture, check, revoke or \
                     list), a `subject`, a `scope` for capture, `now_ms`, and any \
                     stored `consents`, and returns a content-free receipt. A \
                     revoked subject stays revoked. Writes nothing."
                        .into(),
                ),
                params: vec![ParamSpec::json_opt(
                    "input",
                    "JSON object describing the consent call",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["ambient-consent".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "ambient-consent '{\"action\":\"check\",\"subject\":\"asha\"}'".into(),
                ],
            },
            handler: "ambient_consent".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["ambient-consent".into(), "consent".into()],
            related: vec![],
        })
        .unwrap();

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

    builder = builder
        .command(CommandSpec {
            id: "team-rules".into(),
            cli_path: vec!["team-rules".into()],
            slash: SlashSpec {
                name: "team-rules".into(),
                palette: None,
                description: "Fold team rule contributions into one gate verdict".into(),
                long_description: Some(
                    "Reads rule contributions as JSON (an array of {name, effect} objects \
                     or [name, effect] pairs, or an object with a rules array), folds \
                     them with deny over ask over allow, and returns a receipt naming \
                     the deciding rule. Empty input fails closed to ask. Writes nothing."
                        .into(),
                ),
                params: vec![ParamSpec {
                    positional: true,
                    position: Some(0),
                    ..ParamSpec::json(
                        "rules",
                        "JSON array of contributions, or an object with a rules array",
                    )
                }],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["team-rules".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["team-rules <JSON>".into()],
            },
            handler: "team_rules".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["team-rules".into(), "team".into()],
            related: vec![],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "delegation-provenance".into(),
            cli_path: vec!["delegation-provenance".into()],
            slash: SlashSpec {
                name: "delegation-provenance".into(),
                palette: None,
                description: "Walk a subagent delegation chain and its grant budget".into(),
                long_description: Some(
                    "Reads delegation links as JSON (an object with a links array, or a \
                     bare links array; each link carries parent, child and grant_ms), \
                     walks the root-to-leaf chain, and returns the chain, any orphans, \
                     and the chain-only grant budget. Writes nothing."
                        .into(),
                ),
                params: vec![ParamSpec {
                    positional: true,
                    position: Some(0),
                    ..ParamSpec::json(
                        "links",
                        "JSON object with a links array, or a bare links array",
                    )
                }],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["delegation-provenance".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["delegation-provenance <JSON>".into()],
            },
            handler: "delegation_provenance".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["delegation-provenance".into(), "delegation".into()],
            related: vec![],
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
                description: "Show the encrypted-sync cursor".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["sync".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["sync status".into()],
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
                description: "Pull the newest manifest, then push this vault".into(),
                long_description: None,
                params: vec![ParamSpec::string_opt(
                    "phrase",
                    "Recovery phrase; falls back to MEMNOTH_SYNC_PHRASE",
                    "",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::CloudWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["sync".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["sync now --phrase '…'".into()],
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
                description: "Restore this vault from the newest manifest".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string_opt(
                        "phrase",
                        "Recovery phrase; falls back to MEMNOTH_SYNC_PHRASE",
                        "",
                    ),
                    ParamSpec::bool("force", "Replace a vault that exists locally"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::CloudWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["sync".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["sync restore --phrase '…' --force".into()],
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
                description: "Run a headless agent task".into(),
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
            vec![ParamSpec::string("user-id", "The member's user id").positional(0)],
            DangerLevel::Destructive,
            AuthLevel::Cloud,
            "org remove-member usr_1",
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
            "Switch the active organization, by slug as `mn org orgs` reports it",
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
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "teams remove-member team_1 user_1",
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
                description: "Delegate a task to a scoped subagent".into(),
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
            json_output: false,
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
            "Bundle a session for transfer to another machine",
            vec![ParamSpec {
                required: false,
                ..ParamSpec::string("path", "Where to write the bundle")
            }],
            DangerLevel::Safe,
            AuthLevel::None,
            "handoff",
            &["merge"],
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
        cloud_spec(
            "guest-sharing",
            &["guest-sharing"],
            "Scoped guest or contractor sharing over one JSON argument: admit or deny with real expiry",
            vec![ParamSpec {
                positional: true,
                position: Some(0),
                ..ParamSpec::json(
                    "input",
                    "JSON object with a grant object (scope, expires_at_ms) or the same fields flat, plus now_ms",
                )
            }],
            DangerLevel::Safe,
            AuthLevel::None,
            "guest-sharing '{\"grant\":{\"scope\":\"guest\",\"expires_at_ms\":2000},\"now_ms\":1000}'",
            &["incognito-report"],
        ),
        cloud_spec(
            "incognito-report",
            &["incognito-report"],
            "Incognito zero-trace report over one JSON argument: probe surfaces in, receipt out",
            vec![ParamSpec {
                positional: true,
                position: Some(0),
                ..ParamSpec::json(
                    "input",
                    "JSON object with a surfaces array of [surface, residue] pairs or {surface, residue} objects; a bare array also works",
                )
            }],
            DangerLevel::Safe,
            AuthLevel::None,
            "incognito-report '{\"surfaces\":[[\"vault\",0],[\"transcript\",0]]}'",
            &["guest-sharing"],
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
                "world-models",
                &["world-models"],
                "Rolling-origin world-model backtest over an observed history; nothing written",
                vec![
                    ParamSpec::json(
                        "observed",
                        "JSON array of [origin, outcome] pairs, or origin/outcome objects",
                    ),
                    ParamSpec::integer("baseline", "Fixed base rate to beat"),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "world-models --observed '[[1,10],[2,20]]' --baseline 10",
                &["branch-tournaments"],
            );
            spec.slash.palette = Some("world-models <JSON> <baseline>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "branch-tournaments",
                &["branch-tournaments"],
                "Rank speculative branches by quality per token; zero-token branches are refused, nothing written",
                vec![ParamSpec::json(
                    "branches",
                    "JSON array of [name, quality, tokens] triples, or name/quality/tokens objects",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "branch-tournaments --branches '[[\"a\",10,5]]'",
                &["world-models"],
            );
            spec.slash.palette = Some("branch-tournaments <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "dreaming",
                &["dreaming"],
                "Human-gated dreaming over one JSON argument: propose, approve or recall drafts",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: action, drafts, plus content (propose) or id (approve)",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "dreaming '{\"action\":\"recall\",\"drafts\":[]}'",
                &["antibiotics"],
            );
            spec.slash.palette = Some("dreaming <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "antibiotics",
                &["antibiotics"],
                "Poisoned-memory antibiotics over one JSON argument: detect, quarantine or rollback",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: action, corpus of [key, text] pairs, or clean plus stash",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "antibiotics '{\"action\":\"detect\",\"corpus\":[]}'",
                &["dreaming"],
            );
            spec.slash.palette = Some("antibiotics <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "breaking-oracle",
                &["breaking-oracle"],
                "Breaking-change oracle over one JSON argument: removed or reshaped capabilities break, additions pass, unreadable evidence is unknown",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: before and after declaration strings, one capability per line",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                r#"breaking-oracle '{"before":"vault search","after":"vault search\nkg status"}'"#,
                &["capability-auctions"],
            );
            spec.slash.palette = Some("breaking-oracle <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "capability-auctions",
                &["capability-auctions"],
                "Capability auction over one JSON argument: highest bid wins, ties go to the smaller bidder name",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: bids array of [name, amount] pairs or {name, amount} objects",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                r#"capability-auctions '{"bids":[["alpha",10],["beta",50]]}'"#,
                &["breaking-oracle"],
            );
            spec.slash.palette = Some("capability-auctions <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "tool-genome",
                &["tool-genome"],
                "Tool genome fingerprint over one JSON argument: name plus schema, drift blocked",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: name and schema strings, plus optional observed",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                r#"tool-genome '{"name":"notes","schema":"{...}"}'"#,
                &["tool-negotiation"],
            );
            spec.slash.palette = Some("tool-genome <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "tool-negotiation",
                &["tool-negotiation"],
                "Agent-tool negotiation over one JSON argument: tier plus needed, tier 3 never leased downward",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: integer tier and needed fields",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                r#"tool-negotiation '{"tier":2,"needed":1}'"#,
                &["tool-genome"],
            );
            spec.slash.palette = Some("tool-negotiation <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "incident-commander",
                &["incident-commander"],
                "Incident write-approval wall over one JSON argument: a write is \
                 admitted only when its hash still binds and a named human approved it",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: write and hash strings, plus human_approved boolean",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "incident-commander '{\"write\":\"revert a1b2c3d4\",\"hash\":\"...\",\"human_approved\":true}'",
                &["review-jury"],
            );
            spec.slash.palette = Some("incident-commander <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "review-jury",
                &["review-jury"],
                "Code-review jury over one JSON argument: counted verdict, dissent \
                 kept with each juror's rationale",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: jurors array of rows or [name, approve, rationale] \
                     triples, plus optional score and baseline together",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "review-jury '{\"jurors\":[[\"a\",true,\"ok\"],[\"b\",false,\"risky\"]]}'",
                &["incident-commander"],
            );
            spec.slash.palette = Some("review-jury <JSON>".into());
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
                "consent-receipts",
                &["consent-receipts"],
                "Check, revoke or list consent receipts for retrieval; a revoked receipt vetoes retrieval at every later clock",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: action (check, revoke or list), subject, now_ms, consents array",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "consent-receipts '{\"action\":\"list\",\"consents\":[]}'",
                &["receipt"],
            );
            spec.slash.palette = Some("consent-receipts <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "calibration",
                &["calibration"],
                "Empirical calibration bins from labelled outcomes (report only; promotes nothing)",
                vec![
                    ParamSpec::json("labels", "JSON array of labelled observations"),
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "outcomes",
                            "Optional JSON array of verified outcomes for the no-promotion check",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "calibration --labels '[{...}]'",
                &["expert-routing"],
            );
            spec.slash.palette = Some("calibration <JSON>".into());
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
                "registry-listings",
                &["registry-listings"],
                "Count live (verified) registry listings per shelf from a listings JSON batch",
                vec![ParamSpec {
                    required: false,
                    ..ParamSpec::json(
                        "listings",
                        "Listings batch as JSON: an object with a listings array, or the \
                         array itself; each row is {name, version, verified}",
                    )
                }],
                DangerLevel::Safe,
                AuthLevel::None,
                "registry-listings --listings '{\"listings\":[{\"name\":\"skills/review\",\"version\":\"1.0.0\",\"verified\":true}]}'",
                &["forget-proof"],
            );
            spec.slash.palette = Some("registry-listings".into());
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
                &["registry-listings"],
            );
            spec.slash.palette = Some("forget-proof <forgotten>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "deletion-certificate",
                &["deletion-certificate"],
                "Verifiable deletion certificates over one JSON argument: issue or verify",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: op (issue or verify), subject and surfaces for issue, \
                     or certificate for verify, plus secret",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "deletion-certificate '{\"op\":\"issue\",\"subject\":\"subject-42\",\"surfaces\":[\"vault\"],\"secret\":\"...\"}'",
                &["verified-expiry"],
            );
            spec.slash.palette = Some("deletion-certificate <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "verified-expiry",
                &["verified-expiry"],
                "Verified-fact expiry over one JSON argument: a fact and its current evidence",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: fact (id, evidence_hash, expires_at) plus current_evidence_hash",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "verified-expiry '{\"fact\":{\"id\":\"fact-7\",\"evidence_hash\":\"sha256:aaa111\",\"expires_at\":1800000000000},\"current_evidence_hash\":\"sha256:bbb222\"}'",
                &["deletion-certificate"],
            );
            spec.slash.palette = Some("verified-expiry <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "zero-charge",
                &["zero-charge"],
                "Zero-charge metering over one JSON argument: admitted charges, refused and discovery are free",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an outcome string: admitted, refused or discovery",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "zero-charge '{\"outcome\":\"refused\"}'",
                &["no-token-tax"],
            );
            spec.slash.palette = Some("zero-charge <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "no-token-tax",
                &["no-token-tax"],
                "No-token-tax receipt over one JSON argument: the offer partitions into served, blocked and skipped, tax zero",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with offered, served, blocked and skipped counts, nested under offer or flat",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "no-token-tax '{\"offered\":8,\"served\":3,\"blocked\":2,\"skipped\":3}'",
                &["zero-charge"],
            );
            spec.slash.palette = Some("no-token-tax <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "org-hierarchy",
                &["org-hierarchy"],
                "Resolve one setting across org, team and project scopes: narrower wins",
                vec![
                    ParamSpec::json(
                        "scopes",
                        "JSON array of scope declarations, widest first: \
                         <scope>:<key>=<allow|deny>",
                    ),
                    ParamSpec::string("key", "The setting key to resolve"),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "org-hierarchy --scopes '[\"org:share=allow\",\"team:share=deny\"]' --key share",
                &["server-budget"],
            );
            spec.slash.palette = Some("org-hierarchy <JSON> <key>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "server-budget",
                &["server-budget"],
                "Admit or refuse one MCP server budget charge, with a receipt",
                vec![
                    ParamSpec::string("server", "The MCP server being charged"),
                    ParamSpec::integer("cost", "Tokens this charge asks to spend"),
                    ParamSpec::json(
                        "budget",
                        "Budget as a JSON object: ceiling, plus optional spent and server",
                    ),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "server-budget --server filesystem --cost 40 --budget '{\"ceiling\":100,\"spent\":0}'",
                &["org-hierarchy"],
            );
            spec.slash.palette = Some("server-budget <server> <cost> <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "freshness",
                &["freshness"],
                "Evaluate one context freshness record: fresh or stale, with a reversible demote receipt",
                vec![ParamSpec::json(
                    "freshness",
                    "Freshness JSON object: owner, ttl_ms and observed_at, plus optional now_ms",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "freshness '{\"owner\":\"session-42\",\"ttl_ms\":1000,\"observed_at\":10000,\"now_ms\":11000}'",
                &["onboarding-proved"],
            );
            spec.slash.palette = Some("freshness <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "review-inbox",
                &["review-inbox"],
                "Review inbox: approve, decline or undo one inferred memory",
                vec![
                    ParamSpec::enum_param(
                        "action",
                        "Action: approve, decline or undo",
                        vec!["approve".into(), "decline".into(), "undo".into()],
                    ),
                    ParamSpec::string("id", "Id of the inferred memory in the inbox"),
                    ParamSpec::json("inbox", "Inbox as a JSON array of id/disposition rows"),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "review-inbox --action approve --id inferred/stack --inbox '[{\"id\":\"inferred/stack\",\"disposition\":\"pending\"}]'",
                &["guest-sharing"],
            );
            spec.slash.palette = Some("review-inbox <action> <id> <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "onboarding-proved",
                &["onboarding-proved"],
                "Report onboarding steps as proved state: written is not verified",
                vec![ParamSpec::json(
                    "steps",
                    "Steps JSON array of {name, verified} objects, or an object with a steps array",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "onboarding-proved '[{\"name\":\"auth\",\"verified\":true}]'",
                &["freshness", "onboarding"],
            );
            spec.slash.palette = Some("onboarding-proved <JSON>".into());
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
            let mut spec = cloud_spec(
                "tool-repair",
                &["tool-repair"],
                "Autonomous tool repair over one JSON argument: broken plus candidate in, canary-verified receipt out; installs nothing",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with broken and candidate definitions, a bare proposal, or a {proposal, canary, approve} envelope",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "tool-repair '{\"broken\":\"readFile(path)\",\"candidate\":\"readFile(filePath)\"}'",
                &["deprecation-radar"],
            );
            spec.slash.palette = Some("tool-repair <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "deprecation-radar",
                &["deprecation-radar"],
                "Deprecation radar over one tools JSON argument: tools nearing sunset named, dry run only, writes nothing",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a tools array of [name, days] pairs or {name, days} objects, plus optional threshold_days, migrate and target",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "deprecation-radar '{\"tools\":[[\"legacy-tool\",30]]}'",
                &["tool-repair"],
            );
            spec.slash.palette = Some("deprecation-radar <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "auto-wiki",
                &["auto-wiki"],
                "Regenerate a cited team wiki from supplied vault and graph sources; uncited or unresolved claims are refused, stale-evidence claims demoted",
                vec![ParamSpec::json(
                    "sources",
                    "JSON array of {id, text} sources (or [id, text] pairs, an {id: text} map, or an object with a sources array)",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "auto-wiki --sources '[{\"id\":\"vault:team.md\",\"text\":\"Standup is daily [@vault:team.md]\"}]'",
                &["cross-host-namespace"],
            );
            spec.slash.palette = Some("auto-wiki <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "cross-host-namespace",
                &["cross-host-namespace"],
                "Resolve a committed repo binding to the one namespace vault it names; an unbound directory fails closed with no fallback vault",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "bindings",
                            "JSON array of {repo, vault, hash} bindings (or an object with a bindings array); explicit --bindings wins over --input",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "cwd",
                            "Directory to resolve from; defaults to the workspace root",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with bindings and cwd as one argument",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "cross-host-namespace --bindings '[{\"repo\":\"/work/acme\",\"vault\":\"acme-vault\",\"hash\":\"h1\"}]' --cwd /work/acme/src",
                &["auto-wiki"],
            );
            spec.slash.palette = Some("cross-host-namespace".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "host-recipe",
                &["host-recipe"],
                "Render one embedded-host recipe from one JSON argument: env names only, as $NAME references, never verified at render",
                vec![ParamSpec::json(
                    "input",
                    "Recipe JSON object: host, argv and optional env (a name-to-value map, [name, value] pairs or {name, value} objects), or the same under a recipe key",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "host-recipe '{\"host\":\"json-servers\",\"argv\":[\"mn\",\"mcp\",\"serve\"],\"env\":{\"MEMNOTH_MCP_TOKEN\":\"...\"}}'",
                &["cross-host-namespace", "local-mcp-scan"],
            );
            spec.slash.palette = Some("host-recipe <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "host-templates",
                &["host-templates"],
                "Emit the canonical host-client config type matrix from one JSON argument: one kind or a reconciled matrix, with credential references only",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with action (template or matrix), a kind for one template or a kinds array for a matrix",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "host-templates '{\"action\":\"matrix\"}'",
                &["host-recipe"],
            );
            spec.slash.palette = Some("host-templates <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "host-discovery",
                &["host-discovery"],
                "Classify host candidates into Confirmed/Likely/Possible/Unknown from supplied evidence: no probing, every tier traced to named signals",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with candidates array (or the array itself); each candidate has a non-blank path and boolean exists, version_ok and env_named signals",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "host-discovery '{\"candidates\":[{\"path\":\"/opt/host\",\"exists\":true,\"version_ok\":true,\"env_named\":false}]}'",
                &["host-recipe"],
            );
            spec.slash.palette = Some("host-discovery <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "headless-registration",
                &["headless-registration"],
                "Apply idempotent headless registration intent from one JSON argument: no prompt, no terminal, conflicts named and never overwritten",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with desired entries and optional existing entries, each with a host and argv array of strings",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "headless-registration '{\"desired\":[{\"host\":\"ci-host\",\"argv\":[\"mn\",\"mcp\",\"serve\"]}]}'",
                &["host-recipe"],
            );
            spec.slash.palette = Some("headless-registration <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "windows-quoting",
                &["windows-quoting"],
                "Quote a Windows command line and check its positional round trip from one JSON argument: paths with spaces survive quoting and splitting",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with action (quote or roundtrip) and args, an array of strings",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "windows-quoting '{\"action\":\"quote\",\"args\":[\"path with space\"]}'",
                &["host-recipe"],
            );
            spec.slash.palette = Some("windows-quoting <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "local-mcp-scan",
                &["local-mcp-scan"],
                "Score a local MCP fleet from one JSON argument: names, schema_bytes and canary; offline, deterministic, an unobserved canary is never clean",
                vec![ParamSpec::json(
                    "input",
                    "Scan JSON object with optional names array, schema_bytes (one integer or a name-to-count map) and canary {target, launches, findings}",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "local-mcp-scan '{\"names\":[\"mem_search\"],\"schema_bytes\":512}'",
                &["host-recipe"],
            );
            spec.slash.palette = Some("local-mcp-scan <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "benchmark-arena",
                &["benchmark-arena"],
                "Admit benchmark-arena bundle entries over JSON bundles: SHA-256 and honest-denominator gate only, no benchmark is run",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "bundle",
                            "JSON bundle file to read: an array of entries, or an object with an entries array; repeatable",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "Inline bundle JSON: an array of {runner, report, sha256} entries, or an object with an entries array",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "benchmark-arena --bundle arena.json",
                &["local-mcp-scan"],
            );
            spec.slash.palette = Some("benchmark-arena".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "team-mcp-registry",
                &["team-mcp-registry"],
                "Admit or refuse one MCP server call against the team approved catalog: install approval is evidence, the catalog is the gate",
                vec![
                    ParamSpec::string("server", "The MCP server whose call is checked"),
                    ParamSpec::json(
                        "approved",
                        "Team approved catalog as JSON: an array of server names, or an object with an approved array",
                    ),
                    ParamSpec::bool(
                        "principal_approved",
                        "The principal installed or individually approved this server; evidence only, never call permission",
                    ),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "team-mcp-registry --server github --approved '[\"github\",\"linear\"]' --principal-approved",
                &["usage-analytics"],
            );
            spec.slash.palette = Some("team-mcp-registry <server> <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "usage-analytics",
                &["usage-analytics"],
                "Rank context sources from one offer JSON argument: offered partitions into shown and skipped, with no identity fields",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with integer offered, shown and skipped counts, nested under offer or flat",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "usage-analytics '{\"offered\":12,\"shown\":5,\"skipped\":7}'",
                &["team-mcp-registry"],
            );
            spec.slash.palette = Some("usage-analytics <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "drift-alarms",
                &["drift-alarms"],
                "Architecture drift alarms over one JSON argument: raise a rule, \
                 acknowledge its alarm, or suppress it for good",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object: rules array of rule names to raise, actions array \
                     of {op, rule} with op ack or suppress",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "drift-alarms '{\"rules\":[\"schema-split\"],\"actions\":[{\"op\":\"ack\",\"rule\":\"schema-split\"}]}'",
                &["drift"],
            );
            spec.slash.palette = Some("drift-alarms <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "env-contract",
                &["env-contract"],
                "Host env contract over one JSON argument: merge updates into \
                 the existing env, refuse literal secrets by name",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object: optional existing and updates, each an \
                     object of string values or an array of [key, value] pairs",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "env-contract '{\"existing\":{\"PATH\":\"/bin\"},\"updates\":{\"TRACE\":\"debug\"}}'",
                &["env"],
            );
            spec.slash.palette = Some("env-contract <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "workspace-resolver",
                &["workspace-resolver"],
                "Resolve one host workspace root by fixed precedence over a JSON argument",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object: optional pin, project_dir, workspace_folder, \
                     roots and cwd signals",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "workspace-resolver '{\"pin\":\"/repo\",\"cwd\":\"/elsewhere\"}'",
                &["workspace"],
            );
            spec.slash.palette = Some("workspace-resolver <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "tool-filtering",
                &["tool-filtering"],
                "Filter host tools by intersection only over one JSON argument: \
                 admitted and profile narrow, deny removes, widening refused",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object: admitted, profile, deny and requested string lists",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "tool-filtering '{\"admitted\":[\"a\",\"b\"],\"profile\":[\"a\"],\"deny\":[],\"requested\":[\"b\"]}'",
                &["tools"],
            );
            spec.slash.palette = Some("tool-filtering <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "version-skew",
                &["version-skew"],
                "Re-verify host registrations against current version and schema \
                 hashes over one JSON argument",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object: optional registrations and current arrays of \
                     {host, version, schema_hash} objects or [host, version, schema_hash] arrays",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "version-skew '{\"registrations\":[[\"claude\",\"1.0\",\"abc\"]],\"current\":[[\"claude\",\"1.0\",\"abc\"]]}'",
                &["version"],
            );
            spec.slash.palette = Some("version-skew <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "mcp-firewall",
                &["mcp-firewall"],
                "MCP firewall over one JSON argument: admit or refuse one tool \
                 call by tool, class and policy; deny wins, absent policy denies",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object: tool and class strings, policy array of \
                     [key, allowed] rules, optional pivot boolean",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "mcp-firewall '{\"tool\":\"get_issue\",\"class\":\"read\",\"policy\":[[\"tool:get_issue\",true]]}'",
                &["mcp.doctor"],
            );
            spec.slash.palette = Some("mcp-firewall <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "provenance-chain",
                &["provenance-chain"],
                "Walk a sealed provenance receipt chain from steps JSON: genesis \
                 to terminal hashes in order, broken links refused",
                vec![
                    ParamSpec::json(
                        "steps",
                        "Steps JSON array of {id, from, to, hash} objects, or an object \
                         with a steps array plus optional secret and verify_id",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "provenance-chain '[{\"id\":\"ingest\",\"from\":\"\",\"to\":\"extract\",\"hash\":\"h1:...\"}]'",
                &["self-healing-graph"],
            );
            spec.slash.palette = Some("provenance-chain <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "self-healing-graph",
                &["self-healing-graph"],
                "Heal a code-graph edge set from edges JSON: placeholder and \
                 model-suggested edges removed, nothing invented, no tier upgraded",
                vec![
                    ParamSpec::json(
                        "edges",
                        "Edges JSON array of [source, target, tier] rows, or an object \
                         with an edges array",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "self-healing-graph '[[\"a\",\"b\",\"tree-sitter\"],[\"a\",\"c\",\"placeholder\"]]'",
                &["provenance-chain"],
            );
            spec.slash.palette = Some("self-healing-graph <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "allowlist-export",
                &["allowlist-export"],
                "Policy allowlist export over one tools JSON argument: only \
                 non-destructive tools are exported as safe with their hints \
                 pinned, destructive tools are excluded and named, never \
                 exported as safe whatever their hint says",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a tools array of {name, destructive, hint} \
                         objects, or the bare tools array",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "allowlist-export '{\"tools\":[{\"name\":\"read-file\",\"destructive\":false,\"hint\":\"readOnlyHint=true\"},{\"name\":\"wipe-cache\",\"destructive\":true,\"hint\":\"readOnlyHint=true\"}]}'",
                &["custody-badges"],
            );
            spec.slash.palette = Some("allowlist-export <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "custody-badges",
                &["custody-badges"],
                "Custody badges over one entries JSON argument: a slot badges \
                 keyed only when keyed with a non-blank env var name, otherwise \
                 blocked-until-keyed under its name; names only, never values",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with an entries array of {name, env_key, keyed} \
                         objects, or one entry shape the core accepts",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "custody-badges '{\"entries\":[{\"name\":\"service-api-key\",\"env_key\":\"SERVICE_API_KEY\",\"keyed\":true}]}'",
                &["capability-receipt"],
            );
            spec.slash.palette = Some("custody-badges <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "capability-receipt",
                &["capability-receipt"],
                "Hosted capability receipt over one scopes/meter/charged JSON \
                 argument: capability holds only when scopes are present and \
                 the charged amount equals the meter definition; any \
                 token-secret field is ignored and never echoed",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with token_scopes (or scopes), per_call_micros, \
                         unit and charged_micros, flat or nested under meter; a \
                         token_secret field is ignored",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "capability-receipt '{\"token_scopes\":[\"hosted:call\"],\"per_call_micros\":41,\"unit\":\"micros_per_call\",\"charged_micros\":41}'",
                &["allowlist-export"],
            );
            spec.slash.palette = Some("capability-receipt <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "revision-guard",
                &["revision-guard"],
                "Revision-token concurrent-write gate over one JSON argument: \
                 a write applies only while the presented token still matches \
                 the document checksum; a stale token is refused with both \
                 checksums named, and a read-only document refuses before the \
                 token is compared",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with the document's current checksum, the \
                     writer's expected_checksum, the replacement new_content \
                     and an optional read_only flag",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "revision-guard '{\"checksum\":\"cbf29ce484222325\",\"expected_checksum\":\"cbf29ce484222325\",\"new_content\":\"v2\"}'",
                &["session-lease"],
            );
            spec.slash.palette = Some("revision-guard <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "session-lease",
                &["session-lease"],
                "Session-lease fenced claim over current/req JSON: a newer \
                 generation fences the holder out, an equal one held by \
                 another session needs a fork, and a redelivered idempotency \
                 key is already-applied; the receipt names the lease in effect",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with an optional current lease (or null) and \
                     a req lease of {session, generation, idem_key}",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "session-lease '{\"req\":{\"session\":\"s1\",\"generation\":2,\"idem_key\":\"k1\"}}'",
                &["revision-guard"],
            );
            spec.slash.palette = Some("session-lease <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "migration-provenance",
                &["migration-provenance"],
                "Migration provenance over records JSON: records with an id \
                 and origin are carried forward verbatim in input order, a \
                 missing field is named as dropped, and the receipt reconciles \
                 offered = preserved + dropped",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a records array of {id, origin, at_ms} rows",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "migration-provenance '{\"records\":[{\"id\":\"r1\",\"origin\":\"vault\",\"at_ms\":1}]}'",
                &["session-lease"],
            );
            spec.slash.palette = Some("migration-provenance <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "observability",
                &["observability"],
                "SLO error-budget receipt from counts JSON: error rate over the \
                 supplied total, budget remaining, and an explicit rate-limit \
                 pair stated as given; no denominator means unknown, never invented",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "Counts JSON object: total, failures, optional \
                             slo_target_error_rate, and requests together with rate_limit",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        name: "total".into(),
                        description: "Total requests counted over; absent means \
                                      unknown denominator"
                            .into(),
                        param_type: ParamType::Integer {
                            min: None,
                            max: None,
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
                    ParamSpec {
                        name: "failures".into(),
                        description: "Requests that failed".into(),
                        param_type: ParamType::Integer {
                            min: None,
                            max: None,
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
                    ParamSpec {
                        name: "requests".into(),
                        description: "Requests in the rate-limit window; given \
                                      with rate-limit only"
                            .into(),
                        param_type: ParamType::Integer {
                            min: None,
                            max: None,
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
                    ParamSpec {
                        name: "rate_limit".into(),
                        description: "Maximum requests allowed in the window; \
                                      given with requests only"
                            .into(),
                        param_type: ParamType::Integer {
                            min: None,
                            max: None,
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
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "observability --total 1000 --failures 5",
                &["contradictions"],
            );
            spec.slash.palette = Some("observability".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "contradictions",
                &["contradictions"],
                "Surface contradictory claims by negation from claims JSON: both \
                 sides named verbatim and left unmerged until a human resolution \
                 records kept and dropped ids",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "Claims JSON: bare array of {id, text} objects, or an \
                             object with a claims array plus optional keep_id and drop_id",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "claims",
                            "Claims JSON as an alternative to the positional argument; \
                             explicit claims wins",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "contradictions '{\"claims\":[{\"id\":\"c1\",\"text\":\"the service is up\"},{\"id\":\"c2\",\"text\":\"the service is not up\"}]}'",
                &["integrations"],
            );
            spec.slash.palette = Some("contradictions".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "integrations",
                &["integrations"],
                "Connector importer dry run from connector and items JSON: offered \
                 partitions into imported, quarantined and skipped; an unsupported \
                 connector states NOT_SUPPORTED and imports nothing",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object: connector {name, supported} plus items array, \
                             or a connectors array for several connectors",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "connector",
                            "Connector as JSON: a name string or a {name, supported} object",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json("items", "Offered items as a JSON array of strings")
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "integrations '{\"connector\":{\"name\":\"source-a\",\"supported\":true},\"items\":[\"alpha\",\"beta\"]}'",
                &["observability"],
            );
            spec.slash.palette = Some("integrations".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "dual-harness",
                &["dual-harness"],
                "Dual-harness receipt over harnesses JSON: both harnesses must list the server and every env value must be an env reference, never a literal",
                vec![
                    ParamSpec::json(
                        "harnesses",
                        "Harnesses JSON array of {kind, listed, env} entries, or an object with a harnesses array",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "dual-harness '[{\"kind\":\"terminal\",\"listed\":true,\"env\":{\"API_KEY\":\"{env:MN_API_KEY}\"}},{\"kind\":\"editor\",\"listed\":true,\"env\":{}}]'",
                &["self-healing-graph"],
            );
            spec.slash.palette = Some("dual-harness <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "enabled-emission",
                &["enabled-emission"],
                "Enabled/timeout emission over one JSON object: enabled and timeout honoured exactly as given, snippet-only kinds labelled on every line",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with kind, enabled, timeout_ms (alias timeout) and direct; explicit flags win",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string("kind", "The kind being emitted")
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::bool("enabled", "Whether the kind is enabled, emitted as given")
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string("timeout_ms", "Timeout in milliseconds, emitted exactly as given including 0")
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::bool("direct", "Whether the kind registers directly; omitted reads as snippet-only")
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "enabled-emission '{\"kind\":\"local\",\"enabled\":false,\"timeout_ms\":1500,\"direct\":true}'",
                &["dual-harness"],
            );
            spec.slash.palette = Some("enabled-emission".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "v2-fields",
                &["v2-fields"],
                "Post-write V2 fields over one fields JSON object: timeout, protocol, cwd, disabled and env refs as key=value lines; secret-looking env keys must carry env refs",
                vec![
                    ParamSpec::json(
                        "fields",
                        "Fields JSON object with timeout_ms, protocol, cwd, disabled array and env_refs",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "v2-fields '{\"timeout_ms\":1500,\"protocol\":\"stdio\",\"cwd\":\"/work\",\"env_refs\":[\"API_KEY={env:MN_API_KEY}\"]}'",
                &["enabled-emission"],
            );
            spec.slash.palette = Some("v2-fields <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "timeout-policy",
                &["timeout-policy"],
                "Timeout policy over one JSON object: startup and call timeouts refused at zero, read-only disables the mutating list, writable needs explicit approval",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with startup_timeout_ms, call_timeout_ms, read_only, mutating and approval; explicit flags win",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string("startup_timeout_ms", "Startup timeout in milliseconds; refused when zero")
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string("call_timeout_ms", "Per-call timeout in milliseconds; refused when zero")
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::bool("read_only", "Read-only mode; omitted defaults to read-only")
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json("mutating", "Mutating tool names as a JSON array of strings")
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string("approval", "Approval: read-only or writes; required for a writable policy")
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "timeout-policy '{\"startup_timeout_ms\":30000,\"call_timeout_ms\":300000,\"read_only\":true,\"mutating\":[\"write-file\"]}'",
                &["v2-fields"],
            );
            spec.slash.palette = Some("timeout-policy".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "tool-roaming",
                &["tool-roaming"],
                "Reconcile per-host tool counts into one ledger: offered must equal served + blocked + skipped, or it fails closed naming the host",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "hosts",
                            "Per-host counts JSON: an array of {host, offered, served, blocked, skipped} objects, a host-to-counts map, or an object with a hosts array; explicit --hosts wins over --input",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "Whole call as one JSON object with a hosts array",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "tool-roaming --hosts '[{\"host\":\"terminal\",\"offered\":4,\"served\":2,\"blocked\":1,\"skipped\":1}]'",
                &["cross-host-namespace"],
            );
            spec.slash.palette = Some("tool-roaming".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "consolidation-scheduler",
                &["consolidation-scheduler"],
                "Order consolidation proposals by a named policy from items JSON: propose only, team and org rows held, nothing committed",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with an items array and a policy string; explicit --items and --policy win over --input",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "items",
                            "JSON array of [id, score] pairs or {id, score} objects (weight accepted for score)",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "policy",
                            "Policy name: priority, recency, age, id and their aliases; an unknown policy is refused",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "consolidation-scheduler --items '[[\"team/alpha\",9],[\"personal/a\",2]]' --policy priority",
                &["dead-resurrection"],
            );
            spec.slash.palette = Some("consolidation-scheduler".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "dead-resurrection",
                &["dead-resurrection"],
                "Stage dead symbols as owner-labelled proposals, or accept one as its owner; staging alone never revives a symbol",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: {op: stage, symbols: [...]} or {op: accept, staged: [...], name: ...}",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "dead-resurrection '{\"op\":\"stage\",\"symbols\":[\"alice:dead_fn\"]}'",
                &["consolidation-scheduler"],
            );
            spec.slash.palette = Some("dead-resurrection <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "apprenticeship",
                &["apprenticeship"],
                "Learn lessons from repeated corrections over one JSON argument: \
                 a correction repeated in the same context becomes a lesson, a \
                 one-off stays a one-off with its honest count",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with a corrections array of [context, correction] pairs, or the bare corrections array",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "corrections",
                            "Corrections array as JSON; explicit --corrections wins over the positional object",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "apprenticeship '{\"corrections\":[[\"formatting\",\"use four spaces\"],[\"formatting\",\"use four spaces\"]]}'",
                &["change-simulation"],
            );
            spec.slash.palette = Some("apprenticeship".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "change-simulation",
                &["change-simulation"],
                "Simulate a change over before/after declaration snapshots: added, \
                 removed and changed rows joined by declared name, each with a \
                 before/after witness; ambiguous identities are skipped, never guessed",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with before and after arrays of declaration strings",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "before",
                            "Before snapshot as a JSON array of declaration strings; explicit --before wins over the positional object",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "after",
                            "After snapshot as a JSON array of declaration strings; explicit --after wins over the positional object",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "change-simulation '{\"before\":[\"fn alpha(i32) {}\"],\"after\":[\"fn alpha(i64) {}\",\"fn beta() {}\"]}'",
                &["apprenticeship"],
            );
            spec.slash.palette = Some("change-simulation".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "ownership-inference",
                &["ownership-inference"],
                "Ownership inference from explicit attestations only: a path \
                 carrying |owner=<name> names that owner, every other path \
                 abstains and is listed unattested; nothing is guessed",
                vec![ParamSpec::json(
                    "paths",
                    "JSON object with a paths array of strings (or the bare \
                     array); each string may carry an |owner=<name> attestation",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "ownership-inference --paths '{\"paths\":[\"src/payments/refund.rs|owner=alice\",\"src/payments/mod.rs\"]}'",
                &["parcel-shipping"],
            );
            spec.slash.palette = Some("ownership-inference <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "parcel-shipping",
                &["parcel-shipping"],
                "Parcel shipping over one JSON argument: build a \
                 content-hashed manifest from paths rows, or verify one \
                 parcel against its content; a mismatch is stated, not dropped",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object: {paths: [[shard, content], ...]} to build, \
                     or {verify: {id, shard, hash, content}} to verify",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "parcel-shipping '{\"paths\":[[\"shard-a\",\"hello world\"]]}'",
                &["ownership-inference"],
            );
            spec.slash.palette = Some("parcel-shipping <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "sampling-gate",
                &["sampling-gate"],
                "Sampling, roots and elicitation gate over one JSON argument: \
                 admitted only when granted and eliciting, refused by name \
                 otherwise; ordinary requests pass through",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object: kind (also method, request or type), \
                     granted and elicits booleans; absent flags read as false",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "sampling-gate '{\"kind\":\"sampling/createMessage\",\"granted\":true,\"elicits\":true}'",
                &["routing-headers"],
            );
            spec.slash.palette = Some("sampling-gate <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "routing-headers",
                &["routing-headers"],
                "Routing-header decode over one JSON argument: Mcp-Method and \
                 Mcp-Name are both required and the method must match the \
                 expected method; missing or mismatched is refused by name",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object: headers as {name, value} pairs, [name, value] \
                     rows, a name-to-value map or flat beside expected_method, \
                     plus expected_method",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "routing-headers '{\"headers\":{\"Mcp-Method\":\"tools/call\",\"Mcp-Name\":\"mem_search\"},\"expected_method\":\"tools/call\"}'",
                &["origin-validation"],
            );
            spec.slash.palette = Some("routing-headers <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "origin-validation",
                &["origin-validation"],
                "Origin validation over one JSON argument: the origin must \
                 equal one allowed entry byte for byte; missing or foreign \
                 is refused by name in the receipt",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object: origin string (or null/missing) and optional \
                     allowed array of exact origin strings; absent allowed \
                     means the default loopback origins",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "origin-validation '{\"origin\":\"http://127.0.0.1:8788\",\"allowed\":[\"http://127.0.0.1:8788\"]}'",
                &["parcel-shipping"],
            );
            spec.slash.palette = Some("origin-validation <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "http-fallback",
                &["http-fallback"],
                "HTTP fallback typing over one JSON argument: type one entry \
                 from its transport and resolve its scope; stdio and http are \
                 accepted, any other transport or scope is refused by name",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with kind, transport and scope strings; \
                     transport must be stdio or http and scope local, project or user",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "http-fallback '{\"kind\":\"example-server\",\"transport\":\"stdio\",\"scope\":\"local\"}'",
                &["stdio-only"],
            );
            spec.slash.palette = Some("http-fallback <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "stdio-only",
                &["stdio-only"],
                "Stdio-only refusal over one JSON argument: only the stdio \
                 transport is admitted, http is refused as http-not-supported, \
                 other transports are refused by name, and trust is never granted",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a transport string and an optional \
                     trust_flag boolean; the flag never grants trust",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "stdio-only '{\"transport\":\"stdio\",\"trust_flag\":false}'",
                &["http-fallback"],
            );
            spec.slash.palette = Some("stdio-only <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "project-template",
                &["project-template"],
                "Project-scope template over one JSON argument: build one \
                 project or global MCP server entry from scope, server and \
                 argv, or report whether a project entry shadows a global one",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with scope (project or global), server and \
                     argv array for a template, or project and global booleans \
                     for a shadow check",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "project-template '{\"scope\":\"project\",\"server\":\"memnoth\",\"argv\":[\"memnoth\",\"mcp\",\"serve\"]}'",
                &["parcel-shipping"],
            );
            spec.slash.palette = Some("project-template <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "metrics-programme",
                &["metrics-programme"],
                "Metrics programme payback over one cohort JSON argument: the \
                 payback multiple comes from the cohort's own totals only, and \
                 an empty cohort or a zero acquisition denominator is refused \
                 with a null multiple, never a borrowed rate",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with cac_micros, ltv_micros and customers integers",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "metrics-programme '{\"cac_micros\":1000,\"ltv_micros\":3000,\"customers\":2}'",
                &["pilot-programme"],
            );
            spec.slash.palette = Some("metrics-programme <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "pilot-programme",
                &["pilot-programme"],
                "Pilot programme receipt over one pilots JSON argument: only \
                 qualified pilots enter the denominator, unqualified pilots \
                 are excluded by name, and with no qualified pilot the success \
                 rate is null rather than assumed",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a pilots array of {id, qualified, \
                         succeeded} objects, or a bare array of [id, qualified, \
                         succeeded] triples",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "pilot-programme '{\"pilots\":[{\"id\":\"alpha\",\"qualified\":true,\"succeeded\":true}]}'",
                &["metrics-programme", "services-delivery"],
            );
            spec.slash.palette = Some("pilot-programme <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "services-delivery",
                &["services-delivery"],
                "Services delivery report over one engagements JSON argument: \
                 tracked hours are summed and conversion to a subscription is \
                 stated beside its denominator, so with no engagements the \
                 conversion rate is null rather than a fabricated zero",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with an engagements array of {client, \
                         hours, converted} objects",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "services-delivery '{\"engagements\":[{\"client\":\"acme\",\"hours\":10,\"converted\":true}]}'",
                &["pilot-programme"],
            );
            spec.slash.palette = Some("services-delivery <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "permission-retrieval",
                &["permission-retrieval"],
                "Permission-aware retrieval over one JSON argument: \
                 allowed owners' docs reach hits and embeddings, denied docs \
                 are counted only in excluded_count and named nowhere",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a docs array of {id, owner, embedding} \
                     objects and an allowed_owners array of owner strings; an \
                     omitted allowlist allows nobody",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "permission-retrieval '{\"docs\":[{\"id\":\"doc-a\",\"owner\":\"alice\",\"embedding\":[0.1,0.2]}],\"allowed_owners\":[\"alice\"]}'",
                &["docker-import-plan"],
            );
            spec.slash.palette = Some("permission-retrieval <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "zk-lane-matrix",
                &["zk-lane-matrix"],
                "Zero-knowledge lane claim matrix over one lanes JSON argument: \
                 a claimed-private lane in plaintext fails the claim \
                 and is named; unclaimed plaintext lanes do not vote",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a lanes array of {name, plaintext, \
                     claimed_private} objects, or the bare lanes array; both \
                     booleans are required on every lane",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "zk-lane-matrix '{\"lanes\":[{\"name\":\"vault\",\"plaintext\":false,\"claimed_private\":true}]}'",
                &["permission-retrieval"],
            );
            spec.slash.palette = Some("zk-lane-matrix <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "catalogue-probe",
                &["catalogue-probe"],
                "Signed catalogue feed probe over one feed JSON argument: a feed \
                 is live only when signed, reachable and carrying entries; \
                 anything else is refused by its named kill criterion",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object: signed and reachable booleans plus a \
                         non-negative integer entries count",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "catalogue-probe '{\"signed\":true,\"reachable\":true,\"entries\":3}'",
                &["pin-hash"],
            );
            spec.slash.palette = Some("catalogue-probe <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "catalogue-entry",
                &["catalogue-entry"],
                "Catalogue entry translation over one JSON argument: an npm \
                 entry is accepted only when pinned to an exact version, an \
                 http entry passes through as-is, and every other transport \
                 is refused by name",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with name and transport strings and an \
                         optional pinned boolean (defaults to false)",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "catalogue-entry '{\"name\":\"docs@1.2.3\",\"transport\":\"npm\",\"pinned\":true}'",
                &["catalogue-probe"],
            );
            spec.slash.palette = Some("catalogue-entry <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "cliff-identity-probe",
                &["cliff-identity-probe"],
                "Cliff identity probe over one probes/deadline JSON argument: \
                 identity holds only when a repo re-resolved to the same vault \
                 at two distinct times at or before the cliff deadline",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with deadline_ms and a probes array of \
                         {repo, vault, at_ms} objects",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "cliff-identity-probe '{\"deadline_ms\":100,\"probes\":[{\"repo\":\"r\",\"vault\":\"v\",\"at_ms\":10},{\"repo\":\"r\",\"vault\":\"v\",\"at_ms\":20}]}'",
                &["catalogue-entry"],
            );
            spec.slash.palette = Some("cliff-identity-probe <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "audience-kid",
                &["audience-kid"],
                "Audience and kid admission over one token JSON argument: a \
                 token is admitted only when aud matches exactly, kid is known \
                 and the sequence is not revoked; every failure is named",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with aud, kid and revoked_seq (flat or \
                         nested under token), expected_aud, optional \
                         known_kids and optional revoked_seqs",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "audience-kid '{\"aud\":\"mcp://local\",\"kid\":\"k1\",\"revoked_seq\":7,\"expected_aud\":\"mcp://local\",\"known_kids\":[\"k1\"]}'",
                &["cliff-identity-probe"],
            );
            spec.slash.palette = Some("audience-kid <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "pin-hash",
                &["pin-hash"],
                "Sync-schema pin hash over one JSON argument: canonical hash \
                 of name, schema and annotations; a supplied pinned hash \
                 that differs is drift and blocks at publish",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object: name and schema strings, optional \
                         annotations, plus an optional pinned hash to gate \
                         against",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "pin-hash '{\"name\":\"notes\",\"schema\":\"{...}\"}'",
                &["schema-tax"],
            );
            spec.slash.palette = Some("pin-hash <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "schema-tax",
                &["schema-tax"],
                "Host schema tax over one tools JSON argument: loaded schema \
                 bytes are the tax, deferred schemas cost 0 while deferred \
                 under discovery-first loading",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a tools array of {host, \
                         schema_bytes, loaded} objects, or the bare tools \
                         array",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "schema-tax '{\"tools\":[{\"host\":\"local\",\"schema_bytes\":120,\"loaded\":true}]}'",
                &["catalogue-probe"],
            );
            spec.slash.palette = Some("schema-tax <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "mcps-frame",
                &["mcps-frame"],
                "MCP picker first frame over one JSON argument: checkbox state \
                 is shown before any probe, and only checked hosts become write \
                 targets; an empty set names the absence",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with an optional rows array of {host, \
                         checked, probed} objects",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "mcps-frame '{\"rows\":[{\"host\":\"local\",\"checked\":true}]}'",
                &["schema-tax"],
            );
            spec.slash.palette = Some("mcps-frame <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "protocol-negotiation",
                &["protocol-negotiation"],
                "Protocol version negotiation over one JSON argument: the \
                 newest mutual version is selected, fail-closed when none \
                 matches; the discover fields travel with the receipt",
                vec![
                    ParamSpec::json(
                        "input",
                        "A bare array of version strings, or an object with \
                         the offer under clientVersions, client_versions, \
                         supportedVersions, protocolVersions, or a single \
                         clientVersion / protocolVersion",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "protocol-negotiation '{\"clientVersions\":[\"2026-07-28\"]}'",
                &["mcp"],
            );
            spec.slash.palette = Some("protocol-negotiation <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "prompt-gating",
                &["prompt-gating"],
                "Prompts/resources profile gating over one JSON argument: \
                 instruction-bearing surfaces are exposed only on an exact \
                 profile match; withheld surfaces contribute a count, never a body",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with an optional profile string and a \
                         surfaces array of {kind, profile, body} objects",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "prompt-gating '{\"profile\":\"full\",\"surfaces\":[{\"kind\":\"prompt\",\"profile\":\"full\",\"body\":\"hi\"}]}'",
                &["mcp"],
            );
            spec.slash.palette = Some("prompt-gating <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "schema-lint",
                &["schema-lint"],
                "Tools-schema lint over one JSON argument: named failures \
                 across profiles with no green claim behind an empty input; \
                 only the checks the core enforces are claimed",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with an optional profiles array of \
                         {name, tools} objects and an optional destructive \
                         array of honestly destructive tool names",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "schema-lint '{\"profiles\":[{\"name\":\"full\",\"tools\":[]}]}'",
                &["schema-tax"],
            );
            spec.slash.palette = Some("schema-lint <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "governed-defaults",
                &["governed-defaults"],
                "Governed-defaults equality over one JSON argument: the advertised \
                 set must equal the callable set as sets, with no repeats on \
                 either side; a mismatch names both sides",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with advertised and callable arrays of default names",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "governed-defaults '{\"advertised\":[\"alpha\",\"beta\"],\"callable\":[\"alpha\",\"beta\"]}'",
                &["health-tiers"],
            );
            spec.slash.palette = Some("governed-defaults <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "health-tiers",
                &["health-tiers"],
                "MCP server health tier over one probe JSON argument plus now_ms: \
                 the deepest tier the evidence proves, from unregistered to a \
                 successful call listing at least one tool",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with probe fields (registered, server_up, launched, call_ok, tools, at_ms) plus now_ms, or a nested probe object",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "health-tiers '{\"registered\":true,\"server_up\":true,\"launched\":true,\"call_ok\":true,\"tools\":3,\"at_ms\":1000,\"now_ms\":1500}'",
                &["tool-browser"],
            );
            spec.slash.palette = Some("health-tiers <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "tool-browser",
                &["tool-browser"],
                "Tool-browser completeness over one tools JSON argument: a tool is \
                 callable only when advertised and complete (title, output \
                 schema, at least four hints); spawning a hidden tool is a violation",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a tools array of {name, title, has_output_schema, hints, advertised, spawned} rows",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "tool-browser '{\"tools\":[{\"name\":\"search\",\"title\":\"Search\",\"has_output_schema\":true,\"hints\":[\"a\",\"b\",\"c\",\"d\"],\"advertised\":true,\"spawned\":false}]}'",
                &["governed-defaults"],
            );
            spec.slash.palette = Some("tool-browser <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "mission-board",
                &["mission-board"],
                "Mission board over items JSON: work items partitioned into running, \
                 queued and needs-you lanes; an item needing a human is always in \
                 needs-you, and the lane counts reconcile to the total",
                vec![ParamSpec::json(
                    "input",
                    "Items JSON: an array of {id, state, needs_human} objects, or an object with an items array",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "mission-board '{\"items\":[{\"id\":\"w1\",\"state\":\"running\",\"needs_human\":true},{\"id\":\"w2\",\"state\":\"queued\",\"needs_human\":false}]}'",
                &["pinned-packs"],
            );
            spec.slash.palette = Some("mission-board <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "pinned-packs",
                &["pinned-packs"],
                "Pinned context packs over pin, items and trimmed JSON: kept entries are \
                 published only under a non-blank pin, and every trimmed entry is named \
                 in the receipt with its reason",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a pin string, an items array of strings, and a trimmed array of strings",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "pinned-packs '{\"pin\":\"pack-1\",\"items\":[\"alpha\"],\"trimmed\":[\"stale\"]}'",
                &["performance-leagues"],
            );
            spec.slash.palette = Some("pinned-packs <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "performance-leagues",
                &["performance-leagues"],
                "Agent performance-league admission over entrants JSON: at least three \
                 entrants and a present report hash is live, anything else is killed \
                 with its reason named in the receipt",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an entrants unsigned-integer count and a report_hash string, or an entries array",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "performance-leagues '{\"entrants\":3,\"report_hash\":\"abc\"}'",
                &["mission-board"],
            );
            spec.slash.palette = Some("performance-leagues <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "gtm-programmes",
                &["gtm-programmes"],
                "GTM programmes readiness over programmes plus now_ms JSON: a programme \
                 counts only when it names a shipped proof artefact, gaps and overdue \
                 programmes are named by id, and an empty set is a gap, not a pass",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a programmes array of {id, artefact, cadence_days, last_run_ms} rows plus optional now_ms; explicit --programmes/--now-ms win",
                    )
                    .positional(0),
                    ParamSpec::json_opt(
                        "programmes",
                        "Programmes as a JSON array of programme rows",
                    ),
                    integer_flag("now_ms", "Clock reading in milliseconds to evaluate cadence against"),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "gtm-programmes '{\"programmes\":[{\"id\":\"launch\",\"artefact\":\"proof-a\",\"cadence_days\":7,\"last_run_ms\":1000}],\"now_ms\":2000}'",
                &["oss-boundary"],
            );
            spec.slash.palette = Some("gtm-programmes <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "oss-boundary",
                &["oss-boundary"],
                "Open-core boundary scan over lines plus forbidden JSON: violations are \
                 reported by line number only, never line text or matched token, and an \
                 empty scan is not a pass",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with lines and forbidden string arrays; explicit --lines/--forbidden win",
                    )
                    .positional(0),
                    ParamSpec::json_opt("lines", "Lines to scan as a JSON array of strings"),
                    ParamSpec::json_opt(
                        "forbidden",
                        "Forbidden boundary tokens as a JSON array of strings",
                    ),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "oss-boundary '{\"lines\":[\"clean line\",\"bad token here\"],\"forbidden\":[\"bad token\"]}'",
                &["procurement-kit"],
            );
            spec.slash.palette = Some("oss-boundary <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "procurement-kit",
                &["procurement-kit"],
                "Procurement-kit readiness over one answers JSON argument: an answer \
                 resolves only when its evidence artefact is present and dated; every \
                 other answer is named in gaps with its reason",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with an answers array of {question, evidence, dated} rows; explicit --answers wins",
                    )
                    .positional(0),
                    ParamSpec::json_opt("answers", "Answers as a JSON array of answer rows"),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "procurement-kit '{\"answers\":[{\"question\":\"encryption?\",\"evidence\":\"audit-2026\",\"dated\":true}]}'",
                &["gtm-programmes"],
            );
            spec.slash.palette = Some("procurement-kit <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "nested-instructions",
                &["nested-instructions"],
                "Nested instruction chain over one docs JSON argument: documents ordered \
                 root first, nearer key=value lines win per key with provenance named, \
                 and the retained body is capped with truncation reported by name",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a docs array of {path, body} entries (or [path, body] pairs), plus optional cap_bytes",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "nested-instructions '{\"docs\":[{\"path\":\"AGENTS.md\",\"body\":\"mode=base\"},{\"path\":\"src/AGENTS.md\",\"body\":\"mode=near\"}]}'",
                &["trust-ops"],
            );
            spec.slash.palette = Some("nested-instructions <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "trust-ops",
                &["trust-ops"],
                "Trust operations readiness over one controls JSON argument: a control \
                 is covered only with a non-blank evidence pointer, every gap is \
                 named by id, and covered + missing always equals the total supplied",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a controls array of {id, evidence, reviewed_at_ms} rows, or the bare controls array",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "trust-ops '{\"controls\":[{\"id\":\"soc2-readiness\",\"evidence\":\"evidence/soc2-report\",\"reviewed_at_ms\":1000}]}'",
                &["review-bots"],
            );
            spec.slash.palette = Some("trust-ops <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "review-bots",
                &["review-bots"],
                "Pre-merge review-bot suggestions over one findings JSON argument: a \
                 suggestion exists only with its trim receipt, a finding without one \
                 is named as blocked, and the counts always reconcile",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a findings array of {file, claim, trim_receipt} rows, [file, claim, trim_receipt] triples, or [head, trim_receipt] pairs",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "review-bots '{\"findings\":[{\"file\":\"src/pay.rs\",\"claim\":\"retry is unbounded\",\"trim_receipt\":\"trim-1\"}]}'",
                &["nested-instructions"],
            );
            spec.slash.palette = Some("review-bots <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "shared-dreaming",
                &["shared-dreaming"],
                "Shared dreaming fleet over one JSON argument: proposals with identical content fold into one Proposed entry keeping every origin, and merging never approves",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a proposals array of {id, content, origin} rows (or a bare array)",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "shared-dreaming '{\"proposals\":[{\"id\":\"p1\",\"content\":\"daily standup notes\",\"origin\":\"host-a\"},{\"id\":\"p2\",\"content\":\"daily standup notes\",\"origin\":\"host-b\"}]}'",
                &["vault-inheritance"],
            );
            spec.slash.palette = Some("shared-dreaming <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "vault-inheritance",
                &["vault-inheritance"],
                "Vault inheritance over one JSON argument: a transfer takes effect only after its 30-day grace period and never when vetoed; a refusal is a receipt naming the reason",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a transfer {from, to, at_ms, vetoed} or those fields flat, plus now_ms",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "vault-inheritance '{\"transfer\":{\"from\":\"owner\",\"to\":\"heir\",\"at_ms\":1000,\"vetoed\":false},\"now_ms\":2592001000}'",
                &["graph-time-machine"],
            );
            spec.slash.palette = Some("vault-inheritance <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "graph-time-machine",
                &["graph-time-machine"],
                "Graph time machine over one JSON argument: the most recent snapshot at or before at_ms, or found:false when every snapshot is still in the future",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with at_ms and a snapshots array of {at_ms, state} rows",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "graph-time-machine '{\"at_ms\":1500,\"snapshots\":[{\"at_ms\":1000,\"state\":{\"node:a\":\"present\"}},{\"at_ms\":2000,\"state\":{\"node:a\":\"renamed\"}}]}'",
                &["tool-browser"],
            );
            spec.slash.palette = Some("graph-time-machine <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "team-completeness",
                &["team-completeness"],
                "Team completeness over one JSON argument: one trim receipt per \
                 surface (offered = shown + trimmed), or a conflict pair with \
                 both sides preserved and no winner picked",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a surfaces array of {surface, shown, trimmed} \
                     records (or a bare array), or a conflict pair {a, b}",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "team-completeness '{\"surfaces\":[{\"surface\":\"cli\",\"shown\":3,\"trimmed\":1}]}'",
                &["cost-autopilot"],
            );
            spec.slash.palette = Some("team-completeness <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "cost-autopilot",
                &["cost-autopilot"],
                "Cost autopilot savings over one tasks JSON argument: pilot \
                 savings derived from measured baseline and autopilot charges, \
                 labelled derived with its denominator; nothing forecast",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a tasks array of {task, baseline_micros, \
                     autopilot_micros} entries, or the bare tasks array",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "cost-autopilot '{\"tasks\":[{\"task\":\"pilot\",\"baseline_micros\":1000,\"autopilot_micros\":400}]}'",
                &["team-completeness", "push-approvals"],
            );
            spec.slash.palette = Some("cost-autopilot <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "push-approvals",
                &["push-approvals"],
                "Out-of-band push approval over one JSON argument: admitted only \
                 when the approved hash equals the packet SHA-256 and the \
                 decision time is strictly before expiry",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object: {packet: {text, expires_at_ms}, approved_hash, \
                     now_ms}, or the same fields flat at the top level",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "push-approvals '{\"packet\":{\"text\":\"hello\",\"expires_at_ms\":2000},\"approved_hash\":\"<sha256>\",\"now_ms\":1000}'",
                &["cost-autopilot"],
            );
            spec.slash.palette = Some("push-approvals <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "auto-review",
                &["auto-review"],
                "Classifier auto-review verdict over a changes JSON argument: \
                 low only when every change is small and none touches \
                 authentication; anything else routes to a human",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "Changes JSON: an object with a changes array of \
                             {path, lines, touches_auth} rows, or the bare changes array",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "changes",
                            "Changes JSON explicitly; wins over the positional argument",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "auto-review '{\"changes\":[{\"path\":\"docs/guide.md\",\"lines\":12,\"touches_auth\":false}]}'",
                &["leaf-parity"],
            );
            spec.slash.palette = Some("auto-review".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "leaf-parity",
                &["leaf-parity"],
                "Leaf parity over one JSON argument: every clap leaf must \
                 have a registry row and every registry row must name a \
                 leaf clap parses; both directions are named",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with leaves and rows arrays of leaf paths",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "leaves",
                            "Clap leaf paths as a JSON array of strings; wins over input.leaves",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "rows",
                            "Registry row paths as a JSON array of strings; wins over input.rows",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "leaf-parity '{\"leaves\":[\"kg status\"],\"rows\":[\"kg status\"]}'",
                &["auto-review", "completion-parity"],
            );
            spec.slash.palette = Some("leaf-parity".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "completion-parity",
                &["completion-parity"],
                "Completion parity over one JSON argument: a completion \
                 generated for every expected shell and no extra shell; \
                 missing and phantom shells are both named",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with generated and expected shell arrays",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "generated",
                            "Generated shells as a JSON array of strings; wins over input.generated",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "expected",
                            "Expected shells as a JSON array of strings; wins over input.expected",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "completion-parity '{\"generated\":[\"bash\"],\"expected\":[\"bash\"]}'",
                &["leaf-parity"],
            );
            spec.slash.palette = Some("completion-parity".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "omp-config",
                &["omp-config"],
                "Emit direct-JSON config for one stdio server from server and \
                 argv JSON: explicit stdio type, env references only, a \
                 literal env value is refused by key name",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with server, argv and optional env_refs",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string("server", "Server name; wins over input.server")
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "argv",
                            "Command and arguments as a JSON array of strings; wins over input.argv",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "env_refs",
                            "Env references as a JSON array of strings; wins over input.env_refs",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "omp-config '{\"server\":\"memnoth\",\"argv\":[\"memnoth-mcp\",\"serve\"],\"env_refs\":[\"MEMNOTH_TOKEN={env:MEMNOTH_TOKEN}\"]}'",
                &["cline-writer"],
            );
            spec.slash.palette = Some("omp-config".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "cline-writer",
                &["cline-writer"],
                "Merge one server into existing settings JSON text from server \
                 and argv JSON: flat transport fields on the new entry, every \
                 other server and setting preserved",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with server, argv and optional existing settings text",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "existing",
                            "Existing settings JSON text; wins over input.existing",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string("server", "Server name; wins over input.server")
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "argv",
                            "Command and arguments as a JSON array of strings; wins over input.argv",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "cline-writer '{\"existing\":\"{}\",\"server\":\"memnoth\",\"argv\":[\"memnoth\",\"mcp\",\"serve\"]}'",
                &["omp-config", "goose-writer"],
            );
            spec.slash.palette = Some("cline-writer".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "goose-writer",
                &["goose-writer"],
                "Render and merge one YAML extensions entry from entry and \
                 existing JSON: existing lines preserved byte for byte, env \
                 references only, literals refused by name",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with an entry object and optional existing file text, or flat entry fields",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "entry",
                            "Entry as a JSON object with name, transport, argv and env_refs; wins over input.entry",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "existing",
                            "Existing file text; wins over input.existing",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string("name", "Entry name; wins over the entry name")
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "transport",
                            "Entry transport; wins over the entry transport",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "argv",
                            "Command and arguments as a JSON array of strings; wins over entry.argv",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "env_refs",
                            "Env references as a JSON array of strings; wins over entry.env_refs",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "goose-writer '{\"entry\":{\"name\":\"memnoth\",\"transport\":\"stdio\",\"argv\":[\"memnoth\",\"mcp\",\"serve\"],\"env_refs\":[\"MN_API_KEY\"]}}'",
                &["cline-writer", "continue-block"],
            );
            spec.slash.palette = Some("goose-writer".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "continue-block",
                &["continue-block"],
                "Render one standalone YAML server block from server JSON: \
                 name, command and a per-server working directory line, env \
                 references only, no existing document touched",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "Server as a JSON object, flat or under a server key, with name, command, optional cwd and env_refs",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "server",
                            "Server as a JSON object, or a plain server name; wins over input",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string("name", "Server name; wins over server.name")
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "command",
                            "Server command; wins over server.command",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "cwd",
                            "Per-server working directory; wins over server.cwd",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "env_refs",
                            "Env references as a JSON array of strings; wins over server.env_refs",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "continue-block '{\"server\":{\"name\":\"memnoth\",\"command\":\"memnoth-mcp serve\",\"cwd\":\"/work/project\",\"env_refs\":[\"MEMNOTH_API_KEY\"]}}'",
                &["goose-writer"],
            );
            spec.slash.palette = Some("continue-block".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "embed-generator",
                &["embed-generator"],
                "Embed generator over one JSON argument: serialise a \
                 transport, version and pinned flag into an embed config \
                 with cache always off; an unpinned stdio spec is refused",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with transport and version strings and \
                     an optional pinned boolean",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "embed-generator '{\"transport\":\"stdio\",\"version\":\"0.2.0\",\"pinned\":true}'",
                &["governance-addon"],
            );
            spec.slash.palette = Some("embed-generator <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "governance-addon",
                &["governance-addon"],
                "Governance add-on attach rate over pilot teams JSON: the \
                 rate divides exactly the pilot teams supplied, with the \
                 denominator always reported; no teams means a null rate",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a teams array of {id, attached} \
                     objects or [id, attached] pairs, or the bare teams array",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "governance-addon '{\"teams\":[[\"alpha\",true],[\"beta\",false]]}'",
                &["embed-generator"],
            );
            spec.slash.palette = Some("governance-addon <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "sponsored-packs",
                &["sponsored-packs"],
                "Sponsored verified packs gate over cohorts JSON: live only \
                 with at least one prepaid and settled cohort; a prepaid \
                 cohort that has not settled does not count",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a cohorts array of {pack, prepaid, \
                     settled} objects, or the bare cohorts array",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "sponsored-packs '{\"cohorts\":[{\"pack\":\"alpha-pack\",\"prepaid\":true,\"settled\":true}]}'",
                &["governance-addon"],
            );
            spec.slash.palette = Some("sponsored-packs <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "team-routing-check",
                &["team-routing-check"],
                "Honest team-routing check over tenant key plus teams JSON: \
                 an org-keyed key reports G8 team-vs-team isolation \
                 not achievable with the reason named, and an embedded team \
                 id isolates that team only; never claims isolation it \
                 cannot show",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a tenant_key string and an optional teams array of strings; --tenant-key and --teams flags win",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "team-routing-check '{\"tenant_key\":\"org:acme+team\",\"teams\":[\"platform\",\"growth\"]}'",
                &["help-discovery"],
            );
            spec.slash.hidden = true;
            spec
        },
        {
            let mut spec = cloud_spec(
                "help-discovery",
                &["help-discovery"],
                "Help discovery over rows, q and all JSON: grouped \
                 and counted rows with shown plus hidden always equalling \
                 the total, keyword search over verbs and keywords, and \
                 hidden rows only when asked",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a rows array of {verb, group, hidden, keywords} rows plus optional q and all; --rows, --q and --all flags win",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "help-discovery '{\"rows\":[{\"verb\":\"doctor\",\"group\":\"inspect\",\"hidden\":false,\"keywords\":[\"check\"]}],\"q\":\"check\"}'",
                &["input-editing"],
            );
            spec.slash.palette = Some("help-discovery <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "input-editing",
                &["input-editing"],
                "Line input editing over text and op/ops JSON: word \
                 motions, kill word, yank and undo on one line buffer, \
                 applied in order with the kill buffer and history in \
                 the receipt",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a text string, optional cursor and killed, and an op string or ops array; --text, --cursor, --killed, --op and --ops flags win",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "input-editing '{\"text\":\"hello world\",\"op\":\"word_left\"}'",
                &["team-routing-check"],
            );
            spec.slash.palette = Some("input-editing <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "presence-verify",
                &["presence-verify"],
                "Registry presence verify over listings JSON: \
                 verified only when a listing named memnoth is present \
                 with a live detail page; missing and dead-detail \
                 listings are named, dot-form names flagged",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a listings array of {name, detail_live} rows; --listings flag wins",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "presence-verify '{\"listings\":[{\"name\":\"ai.astrivya/memnoth\",\"detail_live\":true}]}'",
                &["plan-mode"],
            );
            spec.slash.palette = Some("presence-verify <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "plan-mode",
                &["plan-mode"],
                "Plan-mode gate over op/mode/approved JSON: \
                 entering Plan is always read-only and chat-only; Plan \
                 moves to Build only when approved, unknown modes \
                 fail closed to Plan",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with an op/action (enter_plan, transition or may_write), a mode/current string and an approved boolean; --op, --action, --mode, --current and --approved flags win",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "plan-mode '{\"op\":\"transition\",\"mode\":\"plan\",\"approved\":true}'",
                &["replay-pieces"],
            );
            spec.slash.palette = Some("plan-mode <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "replay-pieces",
                &["replay-pieces"],
                "Replay pieces over lines JSON: a settled turn \
                 is re-derived from persisted piece ids in order; a torn \
                 final line is skipped and counted, a malformed middle \
                 line fails naming its line number",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a lines array of id|kind|text strings; --lines flag wins",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "replay-pieces '{\"lines\":[\"p-001|user|hello\",\"p-002|assistant|settled\"]}'",
                &["docker-import-plan"],
            );
            spec.slash.palette = Some("replay-pieces <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "docker-import-plan",
                &["docker-import-plan"],
                "Docker import plan over image, digest and tools JSON: \
                 planned only with a digest pinned to 64 hex \
                 characters and at least one tool; unpinned digests are \
                 refused by name, tools always listed sorted",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with image and digest strings and a \
                         tools array of strings; digest pinned means \
                         exactly 64 hex characters, optionally sha256:-prefixed",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "docker-import-plan '{\"image\":\"tools-image\",\"digest\":\"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\",\"tools\":[\"read_file\",\"write_file\"]}'",
                &["embed-generator"],
            );
            spec.slash.palette = Some("docker-import-plan <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "streaming-retry",
                &["streaming-retry"],
                "Streaming-resilience retry decision over attempt and \
                 retries_used JSON: a retry is advised only \
                 before the first delta and inside the retry budget; \
                 auth and post-delta failures always surface",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with an attempt string (connect_error, \
                         auth_error, pre_delta_error, post_delta_error or \
                         success) and an optional unsigned retries_used",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "streaming-retry '{\"attempt\":\"pre_delta_error\",\"retries_used\":1}'",
                &["remembered-grants"],
            );
            spec.slash.palette = Some("streaming-retry <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "remembered-grants",
                &["remembered-grants"],
                "Remembered-grants skip decision over grants, pattern, \
                 tier and now JSON: an exact fresh grant at a \
                 grantable tier skips the prompt unless a revoked, \
                 expired or tier-3 exact-match grant vetoes it",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with pattern and tier, a now_ms \
                         unsigned integer (or its now alias) and a grants \
                         array of {pattern, tier, expires_at_ms, revoked} \
                         objects",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "remembered-grants '{\"pattern\":\"run_command\",\"tier\":2,\"now_ms\":1500,\"grants\":[{\"pattern\":\"run_command\",\"tier\":2,\"expires_at_ms\":2000,\"revoked\":false}]}'",
                &["proposals-wall"],
            );
            spec.slash.palette = Some("remembered-grants <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "proposals-wall",
                &["proposals-wall"],
                "Proposals wall over path and facts JSON: only \
                 a proposed write is admitted, deduped expiry-first; \
                 a direct assert is refused and carries no facts",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a path of direct or proposed \
                         and a facts array of {text, expiry} objects (or \
                         [text, expiry] pairs, or bare strings)",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "proposals-wall '{\"path\":\"proposed\",\"facts\":[{\"text\":\"fact-a\",\"expiry\":100},{\"text\":\"fact-a\",\"expiry\":50}]}'",
                &["frame-scheduling"],
            );
            spec.slash.palette = Some("proposals-wall <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "frame-scheduling",
                &["frame-scheduling"],
                "Frame scheduling over mark/frame JSON ops: dirty \
                 regions drawn once in first-marked order, duplicate marks \
                 coalesced; an empty frame is reported empty",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a marks array of region name \
                         strings (dirty and regions accepted as aliases), \
                         or the bare marks array",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "frame-scheduling '{\"marks\":[\"body\",\"header\",\"body\"]}'",
                &["plain-mode"],
            );
            spec.slash.palette = Some("frame-scheduling <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "plain-mode",
                &["plain-mode"],
                "Plain-mode sweep over lines and plain JSON: in \
                 plain mode every decorative drawing glyph becomes a \
                 space, one per glyph, and the rendered lines are \
                 re-swept and counted fresh",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a required lines array of \
                         strings and an optional plain boolean, default true",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "plain-mode '{\"lines\":[\"ready\"],\"plain\":true}'",
                &["embed-generator"],
            );
            spec.slash.palette = Some("plain-mode <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "tool-discovery",
                &["tool-discovery"],
                "Tool discovery over tools and query JSON: tools \
                 matching every query term load their schema, the rest \
                 stay deferred; saved_bytes is the deferred schema \
                 total computed from the inputs",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a tools array of {name, \
                         schema_bytes} objects and an optional query \
                         string; an empty query loads nothing",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "tool-discovery '{\"tools\":[{\"name\":\"search_files\",\"schema_bytes\":1200},{\"name\":\"run_command\",\"schema_bytes\":800}],\"query\":\"search\"}'",
                &["plain-mode"],
            );
            spec.slash.palette = Some("tool-discovery <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "price-notice",
                &["price-notice"],
                "Pricing policy pack notice over one change JSON argument: \
                 a change is compliant only with the required notice \
                 period and grandfathering; each violation is named with its gap",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with announced_at_ms, effective_at_ms and grandfathers_existing, flat or nested under change",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "price-notice '{\"change\":{\"announced_at_ms\":1700000000000,\"effective_at_ms\":1707776000000,\"grandfathers_existing\":true}}'",
                &["tax-breakup"],
            );
            spec.slash.palette = Some("price-notice <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "tax-breakup",
                &["tax-breakup"],
                "Tax-inclusive display breakup over one lines JSON argument: \
                 the lines must sum exactly to the displayed total; \
                 a mismatch names the total and its signed delta",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a lines array of {base_micros, tax_micros} rows and displayed_total_micros",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "tax-breakup '{\"lines\":[{\"base_micros\":1000,\"tax_micros\":180}],\"displayed_total_micros\":1180}'",
                &["update-policy"],
            );
            spec.slash.palette = Some("tax-breakup <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "update-policy",
                &["update-policy"],
                "Release-update policy over one policy and available JSON \
                 argument: a pinned available version installs, \
                 auto-apply off reports only, otherwise the latest installs",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an available array of version strings, plus optional auto_apply, pinned and channel",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "update-policy '{\"auto_apply\":false,\"pinned\":\"0.2.0\",\"channel\":\"stable\",\"available\":[\"0.2.0\",\"0.3.0\"]}'",
                &["price-notice"],
            );
            spec.slash.palette = Some("update-policy <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "token-budget",
                &["token-budget"],
                "Token-budget receipt over estimator, text and ceiling JSON: \
                 the one estimator is stamped on every receipt and \
                 an override may only tighten the ceiling, never raise it",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with estimator_id, text and ceiling, plus optional override_ceiling and env_floor",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "estimator_id",
                            "Estimator id; wins over input.estimator_id",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string("text", "Text to estimate; wins over input.text")
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::integer(
                            "ceiling",
                            "Token ceiling; wins over input.ceiling",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "token-budget '{\"estimator_id\":\"chars-div-4-v1\",\"text\":\"abcd\",\"ceiling\":100}'",
                &["calls-left"],
            );
            spec.slash.palette = Some("token-budget".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "calls-left",
                &["calls-left"],
                "Calls-left receipt over balance, per-call and displayed JSON: \
                 derived by integer division of the ledger balance \
                 by the caller-supplied per-call charge; a zero charge is 0",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with balance_micros, per_call_micros and optional displayed",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::integer(
                            "balance_micros",
                            "Ledger balance in micros; wins over input.balance_micros",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::integer(
                            "per_call_micros",
                            "Per-call charge in micros; wins over input.per_call_micros",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::integer(
                            "displayed",
                            "Displayed calls-left count to reconcile; wins over input.displayed",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "calls-left '{\"balance_micros\":1000,\"per_call_micros\":250,\"displayed\":4}'",
                &["token-budget", "egress-redactor"],
            );
            spec.slash.palette = Some("calls-left".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "telemetry-privacy",
                &["telemetry-privacy"],
                "Telemetry privacy over one JSON argument: collection \
                 only with explicit consent and no kill-switch, absolute \
                 paths redacted to workspace-relative ids, egress endpoints \
                 listed exactly as declared",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with action (check, redact or inventory), kill_switch and consented booleans, plus path or endpoints",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "telemetry-privacy '{\"action\":\"check\",\"kill_switch\":false,\"consented\":true}'",
                &["text-geometry"],
            );
            spec.slash.palette = Some("telemetry-privacy <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "text-geometry",
                &["text-geometry"],
                "Text geometry over one JSON argument: display width \
                 in terminal cells and single-line ellipsizing that never \
                 splits a wide character or exceeds the width budget",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a text string and an unsigned max_width in terminal cells",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "text-geometry '{\"text\":\"hello world\",\"max_width\":8}'",
                &["theme-resolver"],
            );
            spec.slash.palette = Some("text-geometry <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "theme-resolver",
                &["theme-resolver"],
                "Theme resolver over one JSON argument: environment \
                 theme beats config theme beats the default, and no_color \
                 forces the mono theme over every source",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with optional env_theme and config_theme strings and an optional no_color boolean",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "theme-resolver '{\"env_theme\":\"nord\",\"config_theme\":\"cream\",\"no_color\":false}'",
                &["egress-redactor"],
            );
            spec.slash.palette = Some("theme-resolver <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "import-roundtrip",
                &["import-roundtrip"],
                "Import round-trip check over before/after id snapshot JSON: \
                 lost and added ids are named and the counts reconcile",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with before and after id snapshot arrays, plus an optional kind label",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "before",
                            "Before snapshot as a JSON array of id strings or {id} objects; wins over input.before",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "after",
                            "After snapshot as a JSON array of id strings or {id} objects; wins over input.after",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "kind",
                            "Caller-supplied item kind label, echoed verbatim; wins over input.kind",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "import-roundtrip --before '[\"rule-a\",\"rule-b\"]' --after '[\"rule-b\",\"rule-a\"]' --kind rules",
                &["theme-resolver"],
            );
            spec.slash.palette = Some("import-roundtrip".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "transcript-find",
                &["transcript-find"],
                "Transcript find over lines, needle and seen JSON: every \
                 matching line by index, the next match wrapping to the \
                 first, and whether anything sits below the seen mark",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with lines array, needle string, and optional seen and after counts",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "lines",
                            "Transcript lines as a JSON array of strings; wins over input.lines",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "needle",
                            "Case-sensitive needle to search the lines for; wins over input.needle",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::integer(
                            "seen",
                            "Lines already seen; omitted defaults to the full line count",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::integer(
                            "after",
                            "Line index to step the next match strictly past; wraps to the first match",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "transcript-find --lines '[\"opening line\",\"an alpha hit\"]' --needle alpha --seen 1",
                &["import-roundtrip"],
            );
            spec.slash.palette = Some("transcript-find".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "key-stack",
                &["key-stack"],
                "Keyboard stack over layers and key presses JSON: one press \
                 peels exactly one layer, and a press on an empty stack is \
                 the quit signal",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with layers array plus a key string or a presses array",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "layers",
                            "Starting layers as a JSON array of strings, bottom first; wins over input.layers",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "key",
                            "One key press to apply: esc or ctrl_c; wins over input.key",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "presses",
                            "Press sequence as a JSON array of key names, applied in order; wins over input.presses",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "key-stack --layers '[\"session\",\"palette\",\"modal\"]' --key esc",
                &["transcript-find"],
            );
            spec.slash.palette = Some("key-stack".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "egress-redactor",
                &["egress-redactor"],
                "Egress redaction over text JSON: shaped secrets are \
                 replaced with a fixed placeholder and never echoed in the \
                 receipt or an error",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with a text string, or a bare JSON string",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string("text", "Text to redact; wins over input.text")
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "egress-redactor '{\"text\":\"Authorization: Bearer synthetic-placeholder-value-0001\"}'",
                &["calls-left"],
            );
            spec.slash.palette = Some("egress-redactor".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "legal-brand-ops",
                &["legal-brand-ops"],
                "Legal and brand review cadence over one JSON argument: assets \
                 plus now_ms, overdue assets named, an empty calendar never ready",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: assets array of {name, review_due_ms, reviewed_at_ms} plus a required now_ms integer",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "legal-brand-ops '{\"assets\":[{\"name\":\"guideline\",\"review_due_ms\":1000,\"reviewed_at_ms\":0}],\"now_ms\":2000}'",
                &["egress-redactor"],
            );
            spec.slash.palette = Some("legal-brand-ops <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "ops-rota",
                &["ops-rota"],
                "Ops-rota readiness over one JSON argument: runbooks plus now_ms, \
                 stale and never-exercised runbooks are named gaps",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: runbooks array of {id, exercised_at_ms, steps} plus a required now_ms integer",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "ops-rota '{\"runbooks\":[{\"id\":\"checkout-outage\",\"exercised_at_ms\":1000,\"steps\":12}],\"now_ms\":2000}'",
                &["legal-brand-ops"],
            );
            spec.slash.palette = Some("ops-rota <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "docs-drift",
                &["docs-drift"],
                "Documentation drift over one JSON argument: documented claims \
                 checked against current code text, every drifted claim named",
                vec![ParamSpec::json(
                    "input",
                    "JSON object: claims array of {path, claim, code_ref} plus code as [code_ref, text] pairs or a code_ref-to-text map",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "docs-drift '{\"claims\":[{\"path\":\"guide.md\",\"claim\":\"fn alpha()\",\"code_ref\":\"alpha\"}],\"code\":[[\"alpha\",\"fn alpha()\"]]}'",
                &["ops-rota"],
            );
            spec.slash.palette = Some("docs-drift <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "staged-restore",
                &["staged-restore"],
                "Stage, verify and swap a restore over one store/live/staged/checksum \
                 JSON argument: live is replaced only after the staged bytes \
                 checksum-verify; a mismatch or missing live is a refused receipt",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with store (path-to-string map), live, staged and checksum (expected FNV-1a-64 of the staged bytes)",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "staged-restore '{\"store\":{\"vault.db\":\"old-bytes\"},\"live\":\"vault.db\",\"staged\":\"new-bytes\",\"checksum\":\"b9b032d087ce84f7\"}'",
                &["shelf-diff"],
            );
            spec.slash.palette = Some("staged-restore <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "shelf-diff",
                &["shelf-diff"],
                "Shelf-vs-wire honesty diff over one shelf/wire JSON argument: \
                 every drifting key is named in sorted order; clean \
                 only when both sides are identical as (key, value) sets",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with shelf and wire sides, each an array of [key, value] pairs or a key-to-value map",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "shelf-diff '{\"shelf\":{\"alpha\":\"a-1\"},\"wire\":[[\"alpha\",\"a-1\"]]}'",
                &["corruption-fixture"],
            );
            spec.slash.palette = Some("shelf-diff <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "corruption-fixture",
                &["corruption-fixture"],
                "Planted-corruption check over one edges JSON argument: \
                 placeholder edges are named by endpoint; a graph carrying one \
                 must not be answered from",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an edges array of {from, to, kind} objects and an optional plant boolean",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "corruption-fixture '{\"edges\":[{\"from\":\"parser\",\"to\":\"ast\",\"kind\":\"contains\"}]}'",
                &["staged-restore"],
            );
            spec.slash.palette = Some("corruption-fixture <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "acp-handshake",
                &["acp-handshake"],
                "External-agent handshake over agent, protocol and policy_ok \
                 JSON: attached only on the supported protocol with a \
                 passing policy check; every other offer is refused by name",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with agent, protocol and policy_ok, plus an optional policy_receipt_id; explicit flags win",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string("agent", "External agent name; wins over input.agent")
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "protocol",
                            "Protocol offered by the agent; wins over input.protocol",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::bool(
                            "policy_ok",
                            "The policy check passed; wins over input.policy_ok when present",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "policy_receipt_id",
                            "Policy receipt id; wins over input.policy_receipt_id",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "acp-handshake '{\"agent\":\"external-agent\",\"protocol\":\"acp/1\",\"policy_ok\":true}'",
                &["corruption-fixture"],
            );
            spec.slash.palette = Some("acp-handshake".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "lsp-tools",
                &["lsp-tools"],
                "LSP tools over method, term and rows JSON: diagnostics \
                 are the error rows only, references match a term, definition \
                 is the first exact-name hit or an honest none",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with method, optional term, and rows and/or symbols; explicit flags win",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "method",
                            "Method name: diagnostics, references or definition; wins over input.method",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string("term", "Term to match; wins over input.term")
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "rows",
                            "Rows as a JSON array of strings; wins over input.rows",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "symbols",
                            "Symbols as a JSON array; wins over input.symbols",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "lsp-tools '{\"method\":\"diagnostics\",\"rows\":[\"error: one\",\"ok\"]}'",
                &["acp-handshake"],
            );
            spec.slash.palette = Some("lsp-tools".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "error-envelope",
                &["error-envelope"],
                "Parse-error envelope over text or error JSON: a \
                 missing argument keeps the parser wording, an unknown verb \
                 is named with a fix, both at the usage exit code",
                vec![
                    ParamSpec {
                        required: false,
                        ..ParamSpec::json(
                            "input",
                            "JSON object with text or error, or a {code, message, exit_code} error; explicit flags win",
                        )
                        .positional(0)
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "text",
                            "Parser text to classify; wins over input.text",
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string(
                            "error",
                            "Error text or JSON object to envelope; wins over input.error",
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "error-envelope '{\"text\":\"error: unrecognized subcommand valut\"}'",
                &["lsp-tools"],
            );
            spec.slash.palette = Some("error-envelope".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "repomap-packing",
                &["repomap-packing"],
                "Repomap packing over one syms/budget/map_enabled JSON \
                 argument: mentions rank first, the chat boost \
                 breaks ties, a common definer goes last, packing is a \
                 byte-exact prefix, and map-off packs nothing honestly",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a syms (or symbols) array of {name, mentions, in_chat, common_definer, bytes} rows, a budget (or budget_bytes) integer, and optional map_enabled",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "repomap-packing '{\"syms\":[{\"name\":\"alpha\",\"mentions\":9,\"bytes\":4}],\"budget\":100,\"map_enabled\":true}'",
                &["session-lifecycle"],
            );
            spec.slash.palette = Some("repomap-packing <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "session-lifecycle",
                &["session-lifecycle"],
                "Session lifecycle over one op/id/lines JSON argument: \
                 continue names the last turn, fork copies \
                 without mutating the original, a torn tail is skipped \
                 and counted, and a missing session is refused by name",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an op (or action) string, plus a session object (id/name and turns) for continue/fork or a lines array for a lenient load; a flat id with turns is also taken",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "session-lifecycle '{\"op\":\"load_lenient\",\"lines\":[\"{\\\"turn\\\":1}\"]}'",
                &["steering"],
            );
            spec.slash.palette = Some("session-lifecycle <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "steering",
                &["steering"],
                "Steering interrupts over one ops JSON argument: \
                 a steer raised while busy is enqueued, a mode change \
                 is staged, and both take effect only at the next tool \
                 boundary; nothing running is discarded",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with optional current_mode, a pending array of steers to enqueue, a staged array of modes to stage, and a boundary boolean; an ops array of enqueue/stage/boundary entries is also taken",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "steering '{\"pending\":[\"use the second file\"],\"boundary\":false}'",
                &["repomap-packing"],
            );
            spec.slash.palette = Some("steering <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "comparison-pages",
                &["comparison-pages"],
                "Comparison pages over rows JSON: dated rows render with their evidence date exactly as given; undated rows are named as gaps with winner, loser and evidence withheld",
                vec![ParamSpec {
                    required: false,
                    ..ParamSpec::json(
                        "rows",
                        "Rows as a JSON array of {topic, winner, loser, evidence, dated} objects, or an object with a rows array",
                    )
                    .positional(0)
                }],
                DangerLevel::Safe,
                AuthLevel::None,
                "comparison-pages '[{\"topic\":\"retries\",\"winner\":\"capped\",\"loser\":\"unbounded\",\"evidence\":\"2026-09-01\",\"dated\":true}]'",
                &["temporal-rectangle"],
            );
            spec.slash.palette = Some("comparison-pages".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "temporal-rectangle",
                &["temporal-rectangle"],
                "Bi-temporal rectangle over op/rect JSON: contains answers one (valid, known) point against a rectangle, intersect clamps two rectangles to their overlap or null when they are disjoint on either axis",
                vec![ParamSpec {
                    required: false,
                    ..ParamSpec::json(
                        "input",
                        "JSON object with op contains (rect, valid, known) or op intersect (a, b rectangles)",
                    )
                    .positional(0)
                }],
                DangerLevel::Safe,
                AuthLevel::None,
                "temporal-rectangle '{\"op\":\"contains\",\"rect\":{\"valid_from\":10,\"valid_to\":20,\"known_from\":0,\"known_to\":5},\"valid\":15,\"known\":3}'",
                &["shadow-git"],
            );
            spec.slash.palette = Some("temporal-rectangle".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "shadow-git",
                &["shadow-git"],
                "Shadow checkpoint over op/files JSON: snapshot deep-copies a file map, restore makes the live map byte-identical to the checkpoint and counts changed paths",
                vec![ParamSpec {
                    required: false,
                    ..ParamSpec::json(
                        "input",
                        "JSON object with op snapshot (files map) or op restore (checkpoint or files map plus live map)",
                    )
                    .positional(0)
                }],
                DangerLevel::Safe,
                AuthLevel::None,
                "shadow-git '{\"op\":\"snapshot\",\"files\":{\"a.txt\":\"hello\"}}'",
                &["comparison-pages"],
            );
            spec.slash.palette = Some("shadow-git".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "policy-decide",
                &["policy-decide"],
                "Policy decision over tier, mode and autonomy JSON: \
                 allow, ask or deny with the deciding rule id; an unknown \
                 tier fails closed to T0, an unknown mode or autonomy to \
                 ask, so nothing is waived on a guess",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with tier (T0..T3 or its wire word), \
                         mode (ask, plan, build, debug or review) and \
                         autonomy (ask, accept-edits or auto) strings",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "policy-decide '{\"tier\":\"T2\",\"mode\":\"build\",\"autonomy\":\"ask\"}'",
                &["shadow-git"],
            );
            spec.slash.palette = Some("policy-decide <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "remedy-table",
                &["remedy-table"],
                "Error-recovery remedy table over code/table JSON: \
                 a known code renders its cause, fix and run as one exact \
                 line; an unknown code is refused by name with no generic \
                 fallback row",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a code string and a table array of \
                         {code, cause, fix, run} objects, or a single remedy object",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "remedy-table '{\"code\":\"MN_VAULT_LOCKED\",\"table\":[{\"code\":\"MN_VAULT_LOCKED\",\"cause\":\"vault is locked\",\"fix\":\"close the holding process\",\"run\":\"mn vault status\"}]}'",
                &["policy-decide"],
            );
            spec.slash.palette = Some("remedy-table <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "sandbox-corpus",
                &["sandbox-corpus"],
                "Sandboxing corpus audit over spawns JSON: every \
                 unconfined spawn named by index and path, every secret-shaped \
                 environment value named by key only; values are never echoed",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a spawns array of {path, confined, env} \
                         objects, or the bare spawns array; a missing confined is refused",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "sandbox-corpus '{\"spawns\":[{\"path\":\"tools/helper\",\"confined\":true,\"env\":[\"MODE=release\"]}]}'",
                &["remedy-table"],
            );
            spec.slash.palette = Some("sandbox-corpus <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "startup-trace",
                &["startup-trace"],
                "Startup trace check over segments/budgets JSON: \
                 over-budget and unbudgeted segments are named with their \
                 measured and budgeted milliseconds; empty evidence is \
                 unverified, never a pass",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a segments array of {name, ms} objects and \
                         a budgets array of {name, budget_ms} objects or a name-to-ms object",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "startup-trace '{\"segments\":[{\"name\":\"parse\",\"ms\":40}],\"budgets\":[{\"name\":\"parse\",\"budget_ms\":100}]}'",
                &["sandbox-corpus"],
            );
            spec.slash.palette = Some("startup-trace <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "worktree-spawn",
                &["worktree-spawn"],
                "Fleet worktree spawn over worker, path and create_ok JSON: \
                 a worker is claimed only when its worktree was really created; \
                 a refused spawn carries no claim id and names the failure",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with worker and path strings and a create_ok boolean; a missing create_ok fails closed to a refusal",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "worktree-spawn '{\"worker\":\"worker-alpha\",\"path\":\".memnoth/worktrees/worker-alpha\",\"create_ok\":true}'",
                &["policy-decide"],
            );
            spec.slash.palette = Some("worktree-spawn <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "permission-class",
                &["permission-class"],
                "Permission classification over tool or rows JSON: \
                 one table classifies every tool, unknown tools fail closed \
                 to write, and a screen label that disagrees is flagged by name",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a tool string (optionally a label), or a rows array of [tool, label] pairs",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "permission-class '{\"tool\":\"read_file\"}'",
                &["worktree-spawn"],
            );
            spec.slash.palette = Some("permission-class <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "hook-matcher",
                &["hook-matcher"],
                "Hook matching over event, payload and hooks JSON: \
                 the first matching hook decides, no match allows by name, \
                 and a malformed verdict denies fail-closed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with event and payload strings and an optional hooks array of {event, matcher, verdict} objects",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "hook-matcher '{\"event\":\"tool-call\",\"payload\":\"run ls\",\"hooks\":[{\"event\":\"tool-call\",\"matcher\":\"*\",\"verdict\":\"allow\"}]}'",
                &["permission-class"],
            );
            spec.slash.palette = Some("hook-matcher <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "tool-class",
                &["tool-class"],
                "Tool classification over tool/elevated JSON: \
                 one table decides read, write or destructive, an unlisted \
                 destructive shape escalates, and a destructive tool is \
                 unreachable without elevation",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a tool string (or tools array, or class string) and an optional elevated boolean",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "tool-class '{\"tool\":\"delete_file\",\"elevated\":false}'",
                &["policy-decide"],
            );
            spec.slash.palette = Some("tool-class <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "tail-checkpoint",
                &["tail-checkpoint"],
                "Signed tail checkpoint over op/events/secret JSON: \
                 seal a list of events, or verify a presented list against \
                 a checkpoint offline; truncation, forks and reseals \
                 without the secret are refused",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with op (checkpoint or verify), an events array of strings, a secret string, and a checkpoint object for verify",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "tail-checkpoint '{\"op\":\"checkpoint\",\"events\":[\"boot\",\"login:alice\"],\"secret\":\"s3cret\"}'",
                &["tool-class"],
            );
            spec.slash.palette = Some("tail-checkpoint <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "delegation-doors",
                &["delegation-doors"],
                "Delegation doors over door/write JSON: the model, \
                 TUI and headless doors all resolve to the one session \
                 delegator, and delegated memory persists only by \
                 committing a slice",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a door string (model, tui or headless) and an optional write string",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "delegation-doors '{\"door\":\"model\",\"write\":\"commit_slice\"}'",
                &["tail-checkpoint"],
            );
            spec.slash.palette = Some("delegation-doors <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "focus-contract",
                &["focus-contract"],
                "Focus contract over width/footers JSON: no \
                 invisible focus below 88 columns, and a footer that \
                 advertises a key which does not work is flagged by name",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with an unsigned width and an optional \
                         footers array of {key, label, works} objects",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "focus-contract '{\"width\":88,\"footers\":[{\"key\":\"tab\",\"label\":\"tab pane\",\"works\":true}]}'",
                &["text-geometry"],
            );
            spec.slash.palette = Some("focus-contract <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "pty-budget",
                &["pty-budget"],
                "PTY budget over waits/budget JSON: typed stable \
                 waits consumed in order against one cumulative budget \
                 token; a timeout names the needle that crossed it, and \
                 silence never passes",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a required unsigned budget_ms and \
                         a waits array of {needle, appeared_after_ms} objects",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "pty-budget '{\"budget_ms\":500,\"waits\":[{\"needle\":\"ready\",\"appeared_after_ms\":120}]}'",
                &["frame-scheduling"],
            );
            spec.slash.palette = Some("pty-budget <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "logs-pipeline",
                &["logs-pipeline"],
                "Logs pipeline over lines JSON: one redacting \
                 pipeline in order — shaped secrets replaced, absolute \
                 paths relativized, clean lines unchanged",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a lines array of strings (a line \
                         or text string, a bare array, or a bare string \
                         are also accepted)",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "logs-pipeline '{\"lines\":[\"token=abcdefgh12345678 ready\"]}'",
                &["plain-mode"],
            );
            spec.slash.palette = Some("logs-pipeline <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "provider-plans",
                &["provider-plans"],
                "Provider plans over provider/plans JSON: \
                 only the exact provider's plans are returned, with that \
                 provider's own usage endpoint; an unknown provider yields \
                 an empty list and a null endpoint, never a substitute",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a provider string and a plans array of {provider, endpoint, allowance_calls} objects",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "provider-plans '{\"provider\":\"provider-a\",\"plans\":[{\"provider\":\"provider-a\",\"endpoint\":\"https://provider-a.example/usage\",\"allowance_calls\":1000}]}'",
                &["logs-pipeline"],
            );
            spec.slash.palette = Some("provider-plans <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "model-stamp",
                &["model-stamp"],
                "Model stamp over stamped/current JSON: an exact \
                 model and price-pair match passes; any drifted field is \
                 named in the receipt with a restamp required, and an \
                 unstamped model switch never passes",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with stamped and current objects, each {model, input_micros, output_micros}",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "model-stamp '{\"stamped\":{\"model\":\"model-a\",\"input_micros\":0,\"output_micros\":0},\"current\":{\"model\":\"model-a\",\"input_micros\":0,\"output_micros\":0}}'",
                &["provider-plans"],
            );
            spec.slash.palette = Some("model-stamp <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "decision-point",
                &["decision-point"],
                "Decision point over tier/autonomy JSON: deny, \
                 allow or ask from the consent tier and autonomy level; \
                 an unknown tier or autonomy word fails closed to deny",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a tier number (0..=3) and an autonomy string (ask, accept-edits/accept or auto)",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "decision-point '{\"tier\":2,\"autonomy\":\"auto\"}'",
                &["model-stamp"],
            );
            spec.slash.palette = Some("decision-point <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "context-loader",
                &["context-loader"],
                "Context loader precedence over files JSON: \
                 files ordered root first by path depth, stable within \
                 a depth, provenance named per piece; an empty file list \
                 is an honest empty load",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a files array of {path, content} \
                     objects (or [path, content] pairs)",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "context-loader '{\"files\":[{\"path\":\"crates/foo/AGENTS.md\",\"content\":\"nested rules\"},{\"path\":\"AGENTS.md\",\"content\":\"root rules\"}]}'",
                &["settled-evidence"],
            );
            spec.slash.palette = Some("context-loader <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "settled-evidence",
                &["settled-evidence"],
                "Settled evidence over settled/known JSON: \
                 tool, vault and dropped ids captured verbatim at settle \
                 with derived counts; when known ids are supplied, every \
                 unresolvable id is flagged by class and position",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with optional tool_ids, vault_ids and \
                     dropped string arrays, plus an optional known \
                     string array",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "settled-evidence '{\"tool_ids\":[\"tool-a\"],\"vault_ids\":[\"vault-1\"],\"known\":[\"tool-a\",\"vault-1\"]}'",
                &["graph-query"],
            );
            spec.slash.palette = Some("settled-evidence <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "graph-query",
                &["graph-query"],
                "Graph-query precision floor over rows/floor/cap JSON: \
                 only rows at or above the precision floor are \
                 returned in input order, each naming its witness; a cap \
                 is labelled in the receipt, never applied silently",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a rows array of {term, precision, \
                     witness} objects, an optional floor (or \
                     precision_floor) string, an optional unsigned cap, \
                     and an optional revision string",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "graph-query '{\"floor\":\"lexical\",\"rows\":[{\"term\":\"alpha\",\"precision\":\"unknown\",\"witness\":\"w-alpha\"},{\"term\":\"beta\",\"precision\":\"precise\",\"witness\":\"w-beta\"}]}'",
                &["context-loader"],
            );
            spec.slash.palette = Some("graph-query <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "confidential-gate",
                &["confidential-gate"],
                "Confidential-compute measured-cost ship/kill gate over one JSON argument: ships only when enough samples are measured within the baseline, zero samples hold honestly",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with cost_micros (total over n samples), baseline_micros (per-sample baseline) and n (sample count)",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "confidential-gate '{\"cost_micros\":3000,\"baseline_micros\":200,\"n\":30}'",
                &["cross-host-receipts"],
            );
            spec.slash.palette = Some("confidential-gate <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "cross-host-receipts",
                &["cross-host-receipts"],
                "Reconcile per-host namespace receipts: two distinct hosts agreeing on vault key and binding hash are needed to claim one cross-host vault; a single host cannot claim that",
                vec![ParamSpec::json(
                    "input",
                    "An array of {host, vault_key, binding_hash} receipts (or three-string arrays), or an object with a receipts array",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "cross-host-receipts '[{\"host\":\"host-a\",\"vault_key\":\"acme-main\",\"binding_hash\":\"h1\"},{\"host\":\"host-b\",\"vault_key\":\"acme-main\",\"binding_hash\":\"h1\"}]'",
                &["confidential-gate", "mcp-diagnostics"],
            );
            spec.slash.palette = Some("cross-host-receipts <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "charter-gate",
                &["charter-gate"],
                "Data-trust charter gate over charters JSON: the trust stays live only with two distinct signed organisations and a funded pool; a kill names each failed gate",
                vec![ParamSpec::json(
                    "input",
                    "An array of {org, signed, funded} rows, or an object with a charters array; a blank org never counts as a signer",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "charter-gate '{\"charters\":[{\"org\":\"acme\",\"signed\":true,\"funded\":true},{\"org\":\"globex\",\"signed\":true,\"funded\":false}]}'",
                &["cross-host-receipts", "confidential-gate"],
            );
            spec.slash.palette = Some("charter-gate <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "toll-refusal",
                &["toll-refusal"],
                "Written toll-refusal policy over requests JSON: a written refusal forces every request onto the local lane, and each decision names its reason; no charge amounts are modelled",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a requests array of {lane} rows (local or hosted) and toll_refused_in_writing; an unknown lane fails closed",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "toll-refusal '{\"requests\":[{\"lane\":\"hosted\"}],\"toll_refused_in_writing\":true}'",
                &["charter-gate", "pack-closings"],
            );
            spec.slash.palette = Some("toll-refusal <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "pack-closings",
                &["pack-closings"],
                "Evidence-pack pilot-closing gate over pilots JSON: the gate is live only when two distinct pilots closed using the pack; a kill names the gap",
                vec![ParamSpec::json(
                    "input",
                    "An array of {id, closed_using_pack} rows, or an object with a pilots array; two distinct non-blank closures are required",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "pack-closings '{\"pilots\":[{\"id\":\"p1\",\"closed_using_pack\":true},{\"id\":\"p2\",\"closed_using_pack\":true}]}'",
                &["toll-refusal", "pilot-receipts"],
            );
            spec.slash.palette = Some("pack-closings <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "pilot-receipts",
                &["pilot-receipts"],
                "Published-pilot gate over pilots JSON: the gate is live only when three distinct pilots published a receipt; a kill names the gap",
                vec![ParamSpec::json(
                    "input",
                    "An array of {id, kind, published_receipt} rows, or an object with a pilots array; kind is optional and recorded verbatim",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "pilot-receipts '{\"pilots\":[{\"id\":\"c1\",\"kind\":\"course\",\"published_receipt\":true},{\"id\":\"c2\",\"kind\":\"lab\",\"published_receipt\":true},{\"id\":\"c3\",\"kind\":\"course\",\"published_receipt\":true}]}'",
                &["pack-closings", "charter-gate"],
            );
            spec.slash.palette = Some("pilot-receipts <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "mcp-diagnostics",
                &["mcp-diagnostics"],
                "Redacted MCP host-launch diagnostics bundle over one JSON argument: the last 20 tail lines shaped-redacted, env key names only, failing steps keep the bundle not ok",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with optional steps, tail/lines and env_keys/env; env values are never read into the receipt",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "mcp-diagnostics '{\"steps\":[{\"step\":\"spawn\",\"ok\":true}],\"tail\":[\"server ready\"],\"env_keys\":[\"PATH\"]}'",
                &["cross-host-receipts"],
            );
            spec.slash.palette = Some("mcp-diagnostics <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "config-layers",
                &["config-layers"],
                "Config profile layering over env/project/user JSON: env wins, a project value counts only when the folder is trusted, and an untrusted project is named as skipped rather than silently ignored",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with optional env, project, user, project_trusted and save_next fields; blank layers count as unset",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "config-layers '{\"env\":\"prod\",\"project\":\"dev\",\"project_trusted\":false,\"user\":\"work\"}'",
                &["config-migration"],
            );
            spec.slash.palette = Some("config-layers <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "config-migration",
                &["config-migration"],
                "Versioned config migration over old/new JSON: saved user entries are preserved, only named edits override, and each transaction retains a snapshot of the prior intent",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an old intent (or top-level version/entries), optional new_version, edits and prior_snapshots",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "config-migration '{\"old\":{\"version\":1,\"entries\":{\"theme\":\"dark\"}},\"edits\":{\"theme\":\"light\"}}'",
                &["config-layers"],
            );
            spec.slash.palette = Some("config-migration <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "connect-flow",
                &["connect-flow"],
                "MCP connect-flow receipt over steps JSON: a host is green only when previewed, written and probed, and rollback is owed only after a write",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an optional steps array of {host, previewed, written, probed_ok} rows; missing flags default to false",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "connect-flow '{\"steps\":[{\"host\":\"host-a\",\"previewed\":true,\"written\":true,\"probed_ok\":true}]}'",
                &["config-layers"],
            );
            spec.slash.palette = Some("connect-flow <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "failure-recovery",
                &["failure-recovery"],
                "Sync failure-recovery idempotency gate over one attempt JSON: a duplicate call id is never re-executed, a connect timeout is retried, and an idle timeout is surfaced rather than recorded as applied",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with call_id, connect_ms, idle_ms, connect_limit_ms, idle_limit_ms and an optional seen array of already-applied ids",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "failure-recovery '{\"call_id\":\"call-1\",\"connect_ms\":10,\"idle_ms\":20,\"connect_limit_ms\":100,\"idle_limit_ms\":100}'",
                &["host-upgrade-matrix"],
            );
            spec.slash.palette = Some("failure-recovery <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "host-e2e-harness",
                &["host-e2e-harness"],
                "Per-host e2e harness over fixtures JSON: a host passes only when registered, tools and vault all answer; the receipt states that scoring is hermetic and names every failing host and aspect",
                vec![ParamSpec::json(
                    "input",
                    "JSON array of fixtures, or an object with a fixtures array; each fixture has a host and the boolean aspects registered, tools_ok and vault_ok",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "host-e2e-harness '{\"fixtures\":[{\"host\":\"host-a\",\"registered\":true,\"tools_ok\":true,\"vault_ok\":true}]}'",
                &["failure-recovery"],
            );
            spec.slash.palette = Some("host-e2e-harness <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "host-upgrade-matrix",
                &["host-upgrade-matrix"],
                "Sync host upgrade matrix over cells JSON: broken cells are named as host@version/feature, features with any break are listed, and an empty matrix is reported empty rather than clean",
                vec![ParamSpec::json(
                    "input",
                    "JSON array of cells, or an object with a cells/entries/rows/matrix array; each cell is {host, version, feature, works} or a [host, version, feature, works] array",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "host-upgrade-matrix '{\"cells\":[{\"host\":\"host-a\",\"version\":\"1\",\"feature\":\"kg\",\"works\":true}]}'",
                &["host-e2e-harness"],
            );
            spec.slash.palette = Some("host-upgrade-matrix <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "labor-marketplace",
                &["labor-marketplace"],
                "Agent labor-marketplace escrow settlement over one listing JSON: a delivered, undisputed listing pays out; disputed or undelivered escrow is held, and a zero-funded listing is refused by name",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with id (or listing_id) and escrow_micros, flat or under listing, plus boolean delivered and disputed flags",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "labor-marketplace '{\"id\":\"job-1\",\"escrow_micros\":1000,\"delivered\":true,\"disputed\":false}'",
                &["host-e2e-harness"],
            );
            spec.slash.palette = Some("labor-marketplace <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "live-host-smoke",
                &["live-host-smoke"],
                "Live-host smoke gate over env JSON: a live run is permitted only when the named gate variable is set; a skipped receipt never reads as a pass, and an unmeasured guard is never satisfied",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an env object (or [name, value] pairs) and optional before_hash/after_hash strings; exactly one hash is an error",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "live-host-smoke '{\"env\":{\"MN_HOST_SMOKE\":\"1\"}}'",
                &["org-brain-answers"],
            );
            spec.slash.palette = Some("live-host-smoke <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "org-brain-answers",
                &["org-brain-answers"],
                "Org-brain cited answers over question/sources JSON: only a matching source with a citation id may become a claim; an uncited or unmatched source is trimmed, never copied into the answer",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a question string and a sources array of {id, text} objects; a blank question is refused",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "org-brain-answers '{\"question\":\"reset policy\",\"sources\":[{\"id\":\"s1\",\"text\":\"reset needs approval\"}]}'",
                &["orphan-reaper"],
            );
            spec.slash.palette = Some("org-brain-answers <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "orphan-reaper",
                &["orphan-reaper"],
                "Orphan reaper over procs/live_hosts JSON: names the pids to tree-kill — alive processes whose owner host is not among the live hosts; a live-host or dead process is never named",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a procs array of {pid, owner_host, alive} rows and a live_hosts array of host names",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "orphan-reaper '{\"procs\":[{\"pid\":100,\"owner_host\":\"host-a\",\"alive\":true}],\"live_hosts\":[\"host-b\"]}'",
                &["permissions-drill"],
            );
            spec.slash.palette = Some("orphan-reaper <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "permissions-drill",
                &["permissions-drill"],
                "MCP permissions drill-down over tools JSON: effective allow/ask/deny per tool with floor locks; a mutating tool reachable via a floor allow is flagged by name",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a tools (or rows) array of {tool, decision, floor} objects, or a top-level tools array",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "permissions-drill '{\"tools\":[{\"tool\":\"mem_add_fact\",\"decision\":\"allow\",\"floor\":\"deny\"}]}'",
                &["live-host-smoke"],
            );
            spec.slash.palette = Some("permissions-drill <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "profile-intent",
                &["profile-intent"],
                "MCP profile intent precedence over layers JSON: an explicit deny at any level vetoes every allow, then the most-specific present layer decides; silence fails closed to disabled",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an optional layers array of {scope, enabled} rows; scope is default, project, host or host-project; enabled defaults to false",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "profile-intent '{\"layers\":[{\"scope\":\"default\",\"enabled\":true},{\"scope\":\"host\",\"enabled\":false}]}'",
                &["sandbox-perms"],
            );
            spec.slash.palette = Some("profile-intent <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "sandbox-perms",
                &["sandbox-perms"],
                "Host sandbox permission translation over one kind/tier JSON: tier 0-3 map to deny/allow/ask/prompt-each-time through one table; an unknown kind or out-of-range tier fails closed to deny",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with a kind (or host) string and an unsigned tier integer",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "sandbox-perms '{\"kind\":\"claude\",\"tier\":2}'",
                &["profile-intent"],
            );
            spec.slash.palette = Some("sandbox-perms <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "skill-discovery",
                &["skill-discovery"],
                "Skill discovery preview/loader parity over one manifest JSON: a file loads only when valid and trusted, and preview and loader use the same selector so they cannot drift",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a files array of {path, valid, trusted} rows, or a bare array of the same rows",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "skill-discovery '{\"files\":[{\"path\":\"SKILL.md\",\"valid\":true,\"trusted\":true}]}'",
                &["support-bundle"],
            );
            spec.slash.palette = Some("skill-discovery <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "support-bundle",
                &["support-bundle"],
                "Sync support-bundle receipt over steps/tail/env JSON: the tail is capped at 20 lines and shape-redacted, env is listed by name only, and no submitted value is echoed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with steps, tail and env_keys (or env); steps are {name, ok} rows or [name, ok] pairs, tail is strings, env values are discarded",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "support-bundle '{\"steps\":[{\"name\":\"spawn\",\"ok\":true}],\"tail\":[\"server ready\"],\"env_keys\":[\"PATH\"]}'",
                &["skill-discovery"],
            );
            spec.slash.palette = Some("support-bundle <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "airgapped-vault",
                &["airgapped-vault"],
                "Air-gapped team vault audit over one JSON argument: outbound attempts are named verbatim, an empty pilot fails closed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an attempts array of {dest, kind} objects (or plain destination strings), or a pilot array of destination strings",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "airgapped-vault '{\"attempts\":[{\"dest\":\"/tmp/vault.db\",\"kind\":\"file\"}]}'",
                &["docs-mcp"],
            );
            spec.slash.palette = Some("airgapped-vault <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "docs-mcp",
                &["docs-mcp"],
                "Docs-as-MCP surface over one JSON argument: public pages are served, a private page behaves exactly as an unregistered path",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a pages array of {path, public, body} objects plus a path to serve, or action list to enumerate public paths",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "docs-mcp '{\"action\":\"list\",\"pages\":[{\"path\":\"pricing.md\",\"public\":true,\"body\":\"Pricing\"}]}'",
                &["template-gallery"],
            );
            spec.slash.palette = Some("docs-mcp <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "template-gallery",
                &["template-gallery"],
                "Template gallery over one JSON argument: instantiate {{name}} placeholders or list forked templates; unknown ids are refused",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with action instantiate or forks, a template object or template_id, a templates gallery, vars and used",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "template-gallery '{\"template\":{\"id\":\"welcome\",\"body\":\"Hello {{name}}\"},\"vars\":{\"name\":\"Ada\"}}'",
                &["integration-directory"],
            );
            spec.slash.palette = Some("template-gallery <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "integration-directory",
                &["integration-directory"],
                "Integration directory presence over one JSON argument: origin-tagged activations counted against all activations, untagged rows named",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a listings array of {name, origin, activations} objects; a missing or null array is an empty directory",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "integration-directory '{\"listings\":[{\"name\":\"GitHub\",\"origin\":\"github\",\"activations\":3}]}'",
                &["airgapped-vault"],
            );
            spec.slash.palette = Some("integration-directory <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "memory-dividends",
                &["memory-dividends"],
                "Team memory dividends over one JSON argument: a dividend is earned only when a deposit later changed behaviour, and raw counts travel with the rate",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a contributors array of {contributor, receipts, behaviour_changes} rows, or a bare array of the same",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "memory-dividends '{\"contributors\":[{\"contributor\":\"Ada\",\"receipts\":3,\"behaviour_changes\":2}]}'",
                &["outcome-settlements"],
            );
            spec.slash.palette = Some("memory-dividends <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "outcome-settlements",
                &["outcome-settlements"],
                "Outcome-based settlement gate over one JSON argument: live only on a voluntary settlement at or below the caller's dispute-rate bar",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a caller-supplied bar_permille and a settlements array of {reference, settled, disputed} rows",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "outcome-settlements '{\"bar_permille\":100,\"settlements\":[{\"reference\":\"s1\",\"settled\":true,\"disputed\":false}]}'",
                &["memory-api-pilots"],
            );
            spec.slash.palette = Some("outcome-settlements <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "memory-api-pilots",
                &["memory-api-pilots"],
                "Memory API pilot verdict over one JSON argument: volume and duration must both hold for the same pilot",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a pilots array of {harness, calls_per_week, days} rows, or a bare array of the same",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "memory-api-pilots '{\"pilots\":[{\"harness\":\"h1\",\"calls_per_week\":12000,\"days\":90}]}'",
                &["white-label"],
            );
            spec.slash.palette = Some("memory-api-pilots <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "white-label",
                &["white-label"],
                "White-label bundle gate over one JSON argument: positive spread and a bounded support load, with no amount embedded in the code",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with caller-supplied revenue_micros, cost_micros, support_hours and baseline_hours; an empty object kills by name",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "white-label '{\"revenue_micros\":100,\"cost_micros\":50,\"support_hours\":1,\"baseline_hours\":2}'",
                &["cliff-concierge"],
            );
            spec.slash.palette = Some("white-label <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "cliff-concierge",
                &["cliff-concierge"],
                "Cliff concierge over one JSON argument: every wave must complete at or before its own cliff deadline",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a now_ms non-negative integer and a waves array of {id, deadline_ms, completed_at_ms} rows",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "cliff-concierge '{\"now_ms\":100,\"waves\":[{\"id\":\"w1\",\"deadline_ms\":200,\"completed_at_ms\":150}]}'",
                &["backup-drills"],
            );
            spec.slash.palette = Some("cliff-concierge <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "backup-drills",
                &["backup-drills"],
                "Backup/DR drill over one JSON argument: tombstones and later deletions are replayed, never resurrected by a restore",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an optional op (restore by default), a backup of {id, subjects, tombstones} and a deleted string array",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "backup-drills '{\"backup\":{\"id\":\"b1\",\"subjects\":[\"a\",\"b\"],\"tombstones\":[\"b\"]},\"deleted\":[]}'",
                &["eval-ops"],
            );
            spec.slash.palette = Some("backup-drills <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "eval-ops",
                &["eval-ops"],
                "Eval-ops bundle gate over one JSON argument: a rerun lands only on the exact bundle that was published",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a frozen array of [id, content] pairs, an optional judge_grid of [name, weight] pairs, a hash and expected_hash",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "eval-ops '{\"frozen\":[[\"case-1\",\"first frozen prompt\"]],\"judge_grid\":[[\"helpfulness\",0.5]]}'",
                &["memory-dividends"],
            );
            spec.slash.palette = Some("eval-ops <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "routing-consent",
                &["routing-consent"],
                "Routing consent loop over one proposals JSON argument: accept, decline and pending decisions are recorded in a receipt and no leaderboard is emitted",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a proposals array of {id, candidate, consent} objects, or a bare array of the same rows; mode must be route",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "routing-consent '{\"proposals\":[{\"id\":\"p1\",\"candidate\":\"c1\",\"consent\":\"accept\"}]}'",
                &["lineage-timeline"],
            );
            spec.slash.palette = Some("routing-consent <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "lineage-timeline",
                &["lineage-timeline"],
                "Decision lineage timeline over one decisions JSON argument: outcomes close decisions and a named reopen reopens a decision, counted in a receipt",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a decisions array of {id, at_ms, outcome, reopened} rows and an optional reopen_id to reopen one decision",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "lineage-timeline '{\"decisions\":[{\"id\":\"d1\",\"at_ms\":1,\"outcome\":\"done\"}]}'",
                &["routing-consent"],
            );
            spec.slash.palette = Some("lineage-timeline <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "decision-lineage",
                &["decision-lineage"],
                "Decision lineage titled superset over one decisions JSON argument: titled decisions whose outcomes close them and a named reopen reopens a decision, counted in a receipt",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a decisions array of {id, title, at_ms, outcome, reopened} rows and an optional reopen_id to reopen one decision",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "decision-lineage '{\"decisions\":[{\"id\":\"d1\",\"title\":\"choice\",\"at_ms\":1,\"outcome\":\"done\"}]}'",
                &["lineage-timeline"],
            );
            spec.slash.palette = Some("decision-lineage <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "onboarding-ladder",
                &["onboarding-ladder"],
                "Onboarding mission ladder over one missions JSON argument: a day-1 PR receipt is minted only when every supplied mission is done and force is refused",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a missions array of {id, done} objects, or a bare array of the same rows; force is always refused",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "onboarding-ladder '{\"missions\":[{\"id\":\"m1\",\"done\":true}]}'",
                &["capsule-seal"],
            );
            spec.slash.palette = Some("onboarding-ladder <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "disclosure-proof",
                &["disclosure-proof"],
                "Selective-disclosure proof over one claims JSON argument: revealed claims carry values, withheld claims carry binding digests, and a denied claim is refused by name so no secret identity enters a bundle",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a claims array of {name, value, disclosure} objects (reveal/withhold/denied) or the bare array; action present or verify",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "disclosure-proof '{\"claims\":[{\"name\":\"email\",\"value\":\"a@b\",\"disclosure\":\"withhold\"}]}'",
                &[],
            );
            spec.slash.palette = Some("disclosure-proof <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "poison-quarantine",
                &["poison-quarantine"],
                "Poisoned-memory quarantine gate over one scores JSON argument: a higher score is better and propagation ships only on a strictly positive gain over keys present in both the local and hosted slices",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with local and hosted score pairs, each an array of [key, score] rows or a key-to-score map; scores may be integers or fractions",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "poison-quarantine '{\"local\":[[\"k\",0.5]],\"hosted\":[[\"k\",0.9]]}'",
                &[],
            );
            spec.slash.palette = Some("poison-quarantine <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "evidence-pack",
                &["evidence-pack"],
                "Regulatory evidence pack over one items JSON argument: one manifest names every item, a total, per-kind counts and an integrity digest that a later verify call can re-check",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an items array of {id, kind, at_ms} rows or the bare array; action pack or verify with a pack to re-check",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "evidence-pack '{\"items\":[{\"id\":\"e1\",\"kind\":\"proof\",\"at_ms\":1}]}'",
                &[],
            );
            spec.slash.palette = Some("evidence-pack <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "deadman-switch",
                &["deadman-switch"],
                "Dead-man switch over one switch JSON argument: release needs a reached deadline, an heir who acted and at least one named heir; the timer alone never releases a key",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a switch (deadline_ms, heirs, heartbeats) and op check or heartbeat; now_ms and released_by_heir gate any release",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "deadman-switch '{\"switch\":{\"deadline_ms\":1,\"heirs\":[\"h1\"]},\"now_ms\":2,\"released_by_heir\":true}'",
                &[],
            );
            spec.slash.palette = Some("deadman-switch <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "capsule-seal",
                &["capsule-seal"],
                "Offboarding time capsule over one items/canary JSON argument: items are sealed, canary leaks counted, and a sealed item revived only when named",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an items array of names, an optional canary token, an optional scan of strings and an optional revive name",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "capsule-seal '{\"items\":[\"a\"],\"canary\":\"tok\",\"scan\":[\"clean\"],\"revive\":\"a\"}'",
                &["onboarding-ladder"],
            );
            spec.slash.palette = Some("capsule-seal <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "annotations-hints-trust",
                &["annotations-hints-trust"],
                "Honest tool annotations and hints trust over one JSON argument: the four hints are carried through, named claims are corrected, and a destructive tool is excluded from both admission paths",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a tools array of {name, annotations} rows; each annotations object carries the four boolean hint keys",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "annotations-hints-trust '{\"tools\":[{\"name\":\"vault.search\",\"annotations\":{\"readOnlyHint\":true,\"destructiveHint\":false,\"idempotentHint\":true,\"openWorldHint\":false}}]}'",
                &["capsule-seal"],
            );
            spec.slash.palette = Some("annotations-hints-trust <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "resumability",
                &["resumability"],
                "Notifications resumability over one JSON argument: bounded cursor replay after after_seq, with list_changed subscription and listening state echoed, never a claimed delivery",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an events array of {seq, kind} rows, after_seq, cap, and the caller's list_changed_subscribed and listening flags",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "resumability '{\"events\":[{\"seq\":1,\"kind\":\"tools\"}],\"after_seq\":0,\"cap\":10}'",
                &["annotations-hints-trust"],
            );
            spec.slash.palette = Some("resumability <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "jsonrpc-validate",
                &["jsonrpc-validate"],
                "JSON-RPC pre-dispatch validation over one JSON argument: an id-less or unknown call is refused with a structured code instead of being dispatched",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with method, has_id (or an id field), tool and known_tool; a refusal carries its JSON-RPC code and message",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "jsonrpc-validate '{\"method\":\"tools/call\",\"id\":1,\"tool\":\"vault.search\",\"known_tool\":true}'",
                &["resumability"],
            );
            spec.slash.palette = Some("jsonrpc-validate <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "pagination-follower",
                &["pagination-follower"],
                "Bounded cursor-pagination follower over one JSON argument: repeated and non-string cursors stop the walk and are named, budgets always bound it",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a pages array of {cursor, items, next} rows and optional budgets of max_pages, max_items, max_bytes and max_time_ms",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "pagination-follower '{\"pages\":[{\"cursor\":null,\"items\":[\"a\"],\"next\":null}]}'",
                &["jsonrpc-validate"],
            );
            spec.slash.palette = Some("pagination-follower <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "memory-forensics",
                &["memory-forensics"],
                "Memory forensics replay over one ops/expected JSON argument: replay an ordered fact log, require exact re-derivation of the clean fixture and closed redaction",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an ops array of {op, key, value} rows and an expected object of key/value strings",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "memory-forensics '{\"ops\":[{\"op\":\"set\",\"key\":\"a\",\"value\":\"b\"}],\"expected\":{\"a\":\"b\"}}'",
                &["epistemic-calibration"],
            );
            spec.slash.palette = Some("memory-forensics <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "epistemic-calibration",
                &["epistemic-calibration"],
                "Epistemic calibration over one samples JSON argument: Brier-score asserted vs calibrated confidence on held-out outcomes; a strictly lower calibrated mean beats, otherwise report-only",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a samples array of {asserted, calibrated, outcome} rows; confidences are finite numbers in [0, 1] and outcome is a boolean",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "epistemic-calibration '{\"samples\":[{\"asserted\":0.2,\"calibrated\":0.1,\"outcome\":false}]}'",
                &["meeting-to-memory"],
            );
            spec.slash.palette = Some("epistemic-calibration <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "meeting-to-memory",
                &["meeting-to-memory"],
                "Meeting-to-memory over one records JSON argument: a fixture meets the gate only when speaker misattribution is at or below the ceiling and reviewer acceptance at or above the floor",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a records array of {attributed, actual, accepted} rows; the two speakers are non-blank strings and accepted is a boolean",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "meeting-to-memory '{\"records\":[{\"attributed\":\"a\",\"actual\":\"a\",\"accepted\":true}]}'",
                &["customer-isolation"],
            );
            spec.slash.palette = Some("meeting-to-memory <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "customer-isolation",
                &["customer-isolation"],
                "Customer context-bundle isolation over one JSON argument: zero cross-customer leakage, checked conservatively against a roster; any foreign name is a leak and is refused",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a bundle (customer plus records of {owner, content}) and a roster array of customer names",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "customer-isolation '{\"bundle\":{\"customer\":\"acme\",\"records\":[{\"owner\":\"acme\",\"content\":\"note\"}]},\"roster\":[\"acme\"]}'",
                &["partner-federation-core"],
            );
            spec.slash.palette = Some("customer-isolation <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "partner-federation-core",
                &["partner-federation-core"],
                "Partner-federated memory over one events/certs JSON argument: replay bilateral sign/revoke into an effective grant state, requiring a disclosure certificate for every sign",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an events array of {partner, action} rows and an optional certs object mapping partners to disclosure certificate ids",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "partner-federation-core '{\"events\":[{\"partner\":\"acme\",\"action\":\"sign\"}],\"certs\":{\"acme\":\"cert-1\"}}'",
                &["memory-forensics"],
            );
            spec.slash.palette = Some("partner-federation-core <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "graph-sync-roundtrip",
                &["graph-sync-roundtrip"],
                "Team graph-sync round trip over one JSON argument: canonical encode/decode must reproduce the supplied operations exactly, and duplicate or empty identities are refused by name",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an operations array of {id, kind} rows; a missing or null array is an honest unverified receipt",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "graph-sync-roundtrip '{\"operations\":[{\"id\":\"op-1\",\"kind\":\"upsert\"},{\"id\":\"op-2\",\"kind\":\"delete\"}]}'",
                &["lineage-timeline"],
            );
            spec.slash.palette = Some("graph-sync-roundtrip <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "transcript-visibility",
                &["transcript-visibility"],
                "Transcript visibility narrowing over one JSON argument: a named viewer sees only transcripts whose allowed_viewers names it, with every decision recorded in an audit row",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a viewer string and a transcripts array of {id, allowed_viewers} rows",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "transcript-visibility '{\"viewer\":\"alice\",\"transcripts\":[{\"id\":\"t1\",\"allowed_viewers\":[\"alice\"]}]}'",
                &["customer-isolation"],
            );
            spec.slash.palette = Some("transcript-visibility <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "cost-grounding",
                &["cost-grounding"],
                "Per-call figure grounding over one JSON argument: only counter-sourced figures with a non-zero call denominator are grounded, and the per-call value is derived from supplied totals",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a figures array of {id, source, calls, total_units} rows; source must be a real counter",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "cost-grounding '{\"figures\":[{\"id\":\"hosted-mcp\",\"source\":\"counter\",\"calls\":10,\"total_units\":100}]}'",
                &["lineage-timeline"],
            );
            spec.slash.palette = Some("cost-grounding <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "claim-revision",
                &["claim-revision"],
                "Claim-revision alignment over one JSON argument: a document claim is current only when a lane receipt at the same revision backs it, and every mismatch is named",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with claims and receipts arrays of {lane, revision, shipped} rows",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "claim-revision '{\"claims\":[{\"lane\":\"mcp\",\"revision\":1,\"shipped\":true}],\"receipts\":[{\"lane\":\"mcp\",\"revision\":1,\"shipped\":true}]}'",
                &["lineage-timeline"],
            );
            spec.slash.palette = Some("claim-revision <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "claim-gate",
                &["claim-gate"],
                "CLI-side claim-gate receipt checker over supplied evidence: names each ungated claim by lane and claim; not cloud enforcement and not proof a gate passed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an optional claims array of {lane, claim, gated} rows; every ungated claim is named in the receipt",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "claim-gate '{\"claims\":[{\"lane\":\"mcp\",\"claim\":\"shipped\",\"gated\":true}]}'",
                &["claim-revision"],
            );
            spec.slash.hidden = true;
            spec
        },
        {
            let mut spec = cloud_spec(
                "identity-denial",
                &["identity-denial"],
                "CLI-side identity-denial receipt checker over supplied evidence: grades a supplied principal by named deny rule; performs no authentication",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an optional principal object carrying db_role, state, grant_present and an optional claimed_roles array",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "identity-denial '{\"principal\":{\"db_role\":\"member\",\"state\":\"active\",\"grant_present\":false}}'",
                &["claim-revision"],
            );
            spec.slash.hidden = true;
            spec
        },
        {
            let mut spec = cloud_spec(
                "billing-authority",
                &["billing-authority"],
                "CLI-side billing-authority receipt checker over supplied evidence: grades a supplied actor/action pair by named money rule; moves no money and provisions nothing",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an actor object (role, key_scope, key_bound) and an action string",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "billing-authority '{\"actor\":{\"role\":\"owner\",\"key_scope\":\"write\",\"key_bound\":false},\"action\":\"money_write\"}'",
                &["claim-revision"],
            );
            spec.slash.hidden = true;
            spec
        },
        {
            let mut spec = cloud_spec(
                "mcp-audience",
                &["mcp-audience"],
                "CLI-side MCP-audience receipt checker over supplied evidence: grades supplied mode and scope against a target surface by named rule; verifies no token",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a credential object (mode, scopes) and a surface string; the mint surface also needs requested_scope and approver_scope",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "mcp-audience '{\"credential\":{\"mode\":\"rs256_session\",\"scopes\":[\"mcp:read\"]},\"surface\":\"cloud_api\"}'",
                &["claim-revision"],
            );
            spec.slash.hidden = true;
            spec
        },
        {
            let mut spec = cloud_spec(
                "device-approval-receipt",
                &["device-approval-receipt"],
                "CLI-side device-approval receipt checker over supplied evidence: grades a supplied approver description and scope caps by named rule; approves no device and mints no credential; not cloud enforcement and not proof a gate passed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an approver object (guest, key_project, key_scope, mcp_scope), requested_scope, approver_scope and an echoed expires_at string",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "device-approval-receipt '{\"approver\":{\"guest\":false,\"key_project\":null,\"key_scope\":\"write\",\"mcp_scope\":false},\"requested_scope\":\"write\",\"approver_scope\":\"write\",\"expires_at\":\"2030-01-01T00:00:00Z\"}'",
                &["claim-gate"],
            );
            spec.slash.palette = Some("device-approval-receipt <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "credential-confinement-receipt",
                &["credential-confinement-receipt"],
                "CLI-side credential-confinement receipt checker over supplied evidence: grades caller-supplied lanes against one credential by named reason; resolves no principal and serves no request; not cloud enforcement and not proof a gate passed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with key_project and key_scope (each string or null) and a lanes array of {id, project_id, write} objects",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "credential-confinement-receipt '{\"key_project\":null,\"key_scope\":\"write\",\"lanes\":[{\"id\":\"lane-1\",\"project_id\":\"p1\",\"write\":true}]}'",
                &["claim-gate"],
            );
            spec.slash.palette = Some("credential-confinement-receipt <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "scim-org-scope-receipt",
                &["scim-org-scope-receipt"],
                "CLI-side SCIM org-scope receipt checker over supplied evidence: grades supplied token rows and org ids for one operation by named reason; verifies no token and reads no directory; not cloud enforcement and not proof a gate passed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with presented_digest, token_rows, deployment_digest, deployment_org, org_ids, operation and target_org",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "scim-org-scope-receipt '{\"presented_digest\":\"d\",\"token_rows\":[{\"org\":\"org-1\",\"digest\":\"d\",\"revoked\":false}],\"deployment_digest\":null,\"deployment_org\":null,\"org_ids\":[\"org-1\"],\"operation\":\"list\",\"target_org\":\"org-1\"}'",
                &["claim-gate"],
            );
            spec.slash.palette = Some("scim-org-scope-receipt <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "session-pk-receipt",
                &["session-pk-receipt"],
                "CLI-side session primary-key receipt checker over supplied evidence: grades supplied stored rows and one report by named outcome; writes no database and runs no migration; not cloud enforcement and not proof a gate passed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a rows array of {org, id, owner} objects and a report object with the same three fields",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "session-pk-receipt '{\"rows\":[{\"org\":\"org-1\",\"id\":\"s1\",\"owner\":null}],\"report\":{\"org\":\"org-1\",\"id\":\"s1\",\"owner\":\"u1\"}}'",
                &["claim-gate"],
            );
            spec.slash.palette = Some("session-pk-receipt <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "paid-window-receipt",
                &["paid-window-receipt"],
                "CLI-side paid-window receipt checker over supplied evidence: grades one caller-supplied mandate and action against the paid-window rule; freezes unpaid writes and floors seats in the receipt; moves no money, not cloud enforcement and not proof a gate passed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a mandate object (status, window_open, date_present) and an action string (read, write, sync_bytes or seat), plus seats_claimed and free_seat_floor for a seat action",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "paid-window-receipt '{\"mandate\":{\"status\":\"active\",\"window_open\":true,\"date_present\":true},\"action\":\"write\"}'",
                &["claim-gate"],
            );
            spec.slash.palette = Some("paid-window-receipt <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "audit-dual-write-receipt",
                &["audit-dual-write-receipt"],
                "CLI-side audit dual-write receipt checker over supplied evidence: grades caller-supplied mutation lanes against the single-writer rule; writes no audit row and reaches no sink; not cloud enforcement and not proof a gate passed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a mutations array of {lane, db_row_written, in_tx, export_queued, actor_is_caller, rows_affected, sink_enabled, drops_counted, hand_rolled, metadata_has_secret} rows",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "audit-dual-write-receipt '{\"mutations\":[{\"lane\":\"mcp\",\"db_row_written\":true,\"in_tx\":true,\"export_queued\":true,\"actor_is_caller\":true,\"rows_affected\":1,\"sink_enabled\":true,\"drops_counted\":false,\"hand_rolled\":false,\"metadata_has_secret\":false}]}'",
                &["claim-gate"],
            );
            spec.slash.palette = Some("audit-dual-write-receipt <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "money-leak-receipt",
                &["money-leak-receipt"],
                "CLI-side money-leak receipt checker over supplied evidence: grades caller-supplied ledger events by idempotency and floor; grants no balance and debits no wallet; not cloud enforcement and not proof a gate passed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with applied_period_keys and applied_event_refs string arrays and an events array of {kind, key} rows with optional payment_id, welcome flags, amount fields and state",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "money-leak-receipt '{\"events\":[{\"kind\":\"activate\",\"key\":\"period-1\",\"payment_id\":\"pay-1\"}]}'",
                &["claim-gate"],
            );
            spec.slash.palette = Some("money-leak-receipt <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "erasure-receipt",
                &["erasure-receipt"],
                "CLI-side erasure receipt checker over supplied evidence: grades a caller-supplied purge plan against the erasure-honesty rule; erases and retains nothing; not cloud enforcement and not proof a gate passed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a plan object (subject_hash, certificate_digest, backup_boundary, has_raw_identifier, has_reason_text, tombstone_present) and a lanes array of {lane, action, records_estimate, measured, label_claims_purged} rows",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "erasure-receipt '{\"plan\":{\"subject_hash\":\"h\",\"certificate_digest\":\"d\",\"backup_boundary\":\"b\",\"has_raw_identifier\":false,\"has_reason_text\":false,\"tombstone_present\":true,\"lanes\":[{\"lane\":\"db\",\"action\":\"purge_now\",\"records_estimate\":2,\"measured\":true,\"label_claims_purged\":true},{\"lane\":\"backups\",\"action\":\"expire_by_retention\",\"records_estimate\":3,\"measured\":true,\"label_claims_purged\":false}]}}'",
                &["claim-gate"],
            );
            spec.slash.palette = Some("erasure-receipt <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "host-fixture-gate",
                &["host-fixture-gate"],
                "CLI-side bounded host-fixture gate over supplied evidence: grades caller-supplied host fixtures by distinct-host, dated-evidence and count rules; runs no host, opens no socket and reads no repository; an admissibility checker, NOT the full multi-host pilot proof",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a fixtures array of {host, evidence_date, result} rows, or a bare array of such rows or of [host, evidence_date, result] triples",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "host-fixture-gate '{\"fixtures\":[{\"host\":\"host-a\",\"evidence_date\":\"2026-12-01\",\"result\":\"fail_closed\"},{\"host\":\"host-b\",\"evidence_date\":\"2026-12-02\",\"result\":\"fail_closed\"},{\"host\":\"host-c\",\"evidence_date\":\"2026-12-03\",\"result\":\"fail_closed\"}]}'",
                &["claim-gate"],
            );
            spec.slash.palette = Some("host-fixture-gate <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "metering-liability",
                &["metering-liability"],
                "Credits ledger liability fold over one JSON argument: replay is inert, a void restores only its named spend and liability never goes negative",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a granted signed integer and an allocations array of {ref_id, amount, state} rows (committed or voided)",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "metering-liability '{\"granted\":10,\"allocations\":[{\"ref_id\":\"call-1\",\"amount\":4,\"state\":\"committed\"}]}'",
                &["palette-honesty"],
            );
            spec.slash.palette = Some("metering-liability <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "palette-honesty",
                &["palette-honesty"],
                "Palette honesty over one JSON argument: every command the palette offers must have a runnable counterpart; an unrunable offer is named",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with offered and runnable arrays of command names; every offered name must have a runnable counterpart",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "palette-honesty '{\"offered\":[\"alpha\"],\"runnable\":[\"alpha\"]}'",
                &["metering-liability"],
            );
            spec.slash.palette = Some("palette-honesty <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "evidence-change-expiry",
                &["evidence-change-expiry"],
                "Evidence-change expiry over one JSON argument: the first differing observation expires a fact; no observations leave expiry undecided",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an evidence_hash string and an observed array of hashes; the first differing observation expires the fact",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "evidence-change-expiry '{\"evidence_hash\":\"h0\",\"observed\":[\"h0\",\"h1\"]}'",
                &["task-context-manifest"],
            );
            spec.slash.palette = Some("evidence-change-expiry <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "task-context-manifest",
                &["task-context-manifest"],
                "Task context load manifest over one JSON argument: each recorded load states loaded_from, as_of and its trim reasons",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a non-empty task string and an items array of {loaded_from, as_of, trim_reasons} context-load records",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "task-context-manifest '{\"task\":\"task-1\",\"items\":[{\"loaded_from\":\"vault/note-7\",\"as_of\":\"rev-3\"}]}'",
                &["evidence-change-expiry"],
            );
            spec.slash.palette = Some("task-context-manifest <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "skills-library",
                &["skills-library"],
                "Shared skills/playbooks library over one JSON argument: export a pinned manifest with provenance, or import one that refuses a tampered body",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a skills array of {id, body, pinned?} rows to export, or a manifest object carrying skills rows and their hashes to import",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "skills-library '{\"skills\":[{\"id\":\"review-loop\",\"body\":\"read the diff\",\"pinned\":true}]}'",
                &["team-context-api"],
            );
            spec.slash.palette = Some("skills-library <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "team-context-api",
                &["team-context-api"],
                "Team context API over one JSON argument: an external scope is admitted only when listed; the eval suite names every mismatch with its denominator",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a scope string, a policy object holding allowed_scopes (or allowed_scopes at the top level), and an optional evals array of {id, expected, actual} cases",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "team-context-api '{\"policy\":{\"allowed_scopes\":[\"context:read\"]},\"scope\":\"context:read\"}'",
                &["shared-sessions"],
            );
            spec.slash.palette = Some("team-context-api <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "shared-sessions",
                &["shared-sessions"],
                "Shared sessions over one JSON argument: a provenance packet enters shared memory only when a distinct approver reviews it; refusals stay named",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a packets array of {author, approver?, claim} rows (or one packet object); author and claim are required strings and approver must differ from author",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "shared-sessions '{\"packets\":[{\"author\":\"alice\",\"approver\":\"bob\",\"claim\":\"the window moved\"}]}'",
                &["community-governance"],
            );
            spec.slash.palette = Some("shared-sessions <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "community-governance",
                &["community-governance"],
                "Community/supply governance over one JSON argument: policies are counted against their total and audits past their cadence are named overdue",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a policies array of {id, published, cadence_days, last_audit_ms} rows and an optional now_ms clock reading",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "community-governance '{\"policies\":[{\"id\":\"oss-policy\",\"published\":true,\"cadence_days\":30,\"last_audit_ms\":0}]}'",
                &["skills-library"],
            );
            spec.slash.palette = Some("community-governance <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "summary-proof",
                &["summary-proof"],
                "Proof-carrying summaries over one claims JSON argument: each line binds a source span and ledger id into a proof; a tampered span, ledger id or descendant is refused by name",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a claims array of leaf {text, span, ledger_id} or composite {text, children} rows, or a bare array of the same; empty is an honest empty receipt",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "summary-proof '{\"claims\":[{\"text\":\"a\",\"span\":\"s1\",\"ledger_id\":\"L1\"}]}'",
                &["teammate-persona"],
            );
            spec.slash.palette = Some("summary-proof <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "teammate-persona",
                &["teammate-persona"],
                "Synthetic teammate personas over one cards JSON argument: a card ships only with an explicit synthetic flag and a non-empty label and role; anything else halts the run",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a cards array of {label, role, synthetic} rows, or a bare array; synthetic must be exactly true or the whole run halts",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "teammate-persona '{\"cards\":[{\"label\":\"scout\",\"role\":\"recon\",\"synthetic\":true}]}'",
                &["sandbox-red-team"],
            );
            spec.slash.palette = Some("teammate-persona <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "sandbox-red-team",
                &["sandbox-red-team"],
                "Autonomous red-team campaign board over one probes JSON argument: an escaped probe is a stop-ship refusal and an unknown verdict fails closed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a probes array of {id, verdict} rows where verdict is contained or escaped, or a bare array of the same",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "sandbox-red-team '{\"probes\":[{\"id\":\"p1\",\"verdict\":\"contained\"}]}'",
                &["memory-compile"],
            );
            spec.slash.palette = Some("sandbox-red-team <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "memory-compile",
                &["memory-compile"],
                "Memory compiler over one slots/budget JSON argument: retarget diff of added and removed names, with a verified diet fallback when a required slot does not fit",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a slots array of {name, weight, required} rows and a budget, plus optional previous names and a verify flag",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "memory-compile '{\"slots\":[{\"name\":\"core\",\"weight\":2,\"required\":true}],\"budget\":4,\"verify\":true}'",
                &["summary-proof"],
            );
            spec.slash.palette = Some("memory-compile <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "watchdog-proposals",
                &["watchdog-proposals"],
                "Propose-only watchdog proposals feed: signals and decisions fold into a precision/futility receipt; suspension is only suggested, never performed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with signals and decisions arrays and a policy object carrying min_confidence, min_precision and futility_streak",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "watchdog-proposals '{\"signals\":[{\"id\":\"s1\",\"kind\":\"k\",\"confidence\":900}],\"decisions\":[],\"policy\":{\"min_confidence\":500,\"min_precision\":700,\"futility_streak\":3}}'",
                &[],
            );
            spec.slash.palette = Some("watchdog-proposals <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "twin-receipt-parity",
                &["twin-receipt-parity"],
                "Cross-editor twin parity: receipts must be byte-identical across at least two distinct editors",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a receipts array of [editor, receipt] pairs (or {editor, receipt} rows), or a bare array of the same",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "twin-receipt-parity '{\"receipts\":[[\"editor-a\",\"same\"],[\"editor-b\",\"same\"]]}'",
                &[],
            );
            spec.slash.palette = Some("twin-receipt-parity <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "index-exit-receipt",
                &["index-exit-receipt"],
                "Exit-ramp dry run: a resolved index counts a bounded import plan, with no runtime import performed",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an index object (tier, symbols, edges) and an optional baseline_symbols integer for comparison",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "index-exit-receipt '{\"index\":{\"tier\":\"resolved\",\"symbols\":[\"s1\"],\"edges\":[]},\"baseline_symbols\":0}'",
                &[],
            );
            spec.slash.palette = Some("index-exit-receipt <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "wiki-citation-gate",
                &["wiki-citation-gate"],
                "Local wiki citation gate: a page enters the wiki only when every citation resolves to a committed file",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a pages array of {path, citations} rows and a committed_files array; citations must resolve to committed files",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "wiki-citation-gate '{\"pages\":[{\"path\":\"docs/a.md\",\"citations\":[\"docs/b.md\"]}],\"committed_files\":[\"docs/b.md\"]}'",
                &[],
            );
            spec.slash.palette = Some("wiki-citation-gate <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "custody-grants",
                &["custody-grants"],
                "Local custody drift board over one grants JSON argument: a grant is suspended when its pinned digest differs from the observed one and no secret value is ever reported",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a grants array of {name, secret, pinned, observed} rows, or a single grant object, or a bare grant; a literal secret field is refused by name",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "custody-grants '{\"grants\":[{\"name\":\"g1\",\"secret\":\"slot-a\",\"pinned\":\"d1\",\"observed\":\"d1\"}]}'",
                &["scope-subscriptions"],
            );
            spec.slash.palette = Some("custody-grants <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "scope-subscriptions",
                &["scope-subscriptions"],
                "Scope transitions and subscriptions over one JSON argument: promotions, demotions and unchanged facts are receipted and a subscription fires only on change",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an ordered scopes array (low to high), a facts array of {id, from, to, verified, contradicted} rows and a subscriptions array of {id, watch} rows",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "scope-subscriptions '{\"scopes\":[\"private\",\"team\"],\"facts\":[{\"id\":\"f1\",\"from\":\"private\",\"to\":\"team\",\"verified\":true,\"contradicted\":false}],\"subscriptions\":[{\"id\":\"s1\",\"watch\":\"f1\"}]}'",
                &["query-verb-unifier"],
            );
            spec.slash.palette = Some("scope-subscriptions <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "query-verb-unifier",
                &["query-verb-unifier"],
                "Single query admission surface over one aliases JSON argument: aliases are admitted only at the declared precision; label drift and ambiguous names are refused",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a declared_precision string, an aliases array of {name, target, precision} rows and an optional fixtures array of {alias, expected_target} parity rows",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "query-verb-unifier '{\"declared_precision\":\"symbol\",\"aliases\":[{\"name\":\"sym\",\"target\":\"kg.symbol\",\"precision\":\"symbol\"}],\"fixtures\":[{\"alias\":\"sym\",\"expected_target\":\"kg.symbol\"}]}'",
                &["scip-separation"],
            );
            spec.slash.palette = Some("query-verb-unifier <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "scip-separation",
                &["scip-separation"],
                "Precise-import tier separation over one occurrences JSON argument: compiler and lexical tiers stay apart and a mismatched source is refused, never relabelled",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an occurrences array of {symbol, tier, source} rows; tier is scip or lexical and source is compiler or lexical",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "scip-separation '{\"occurrences\":[{\"symbol\":\"kg.status\",\"tier\":\"scip\",\"source\":\"compiler\"}]}'",
                &["coverage-envelope"],
            );
            spec.slash.palette = Some("scip-separation <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "coverage-envelope",
                &["coverage-envelope"],
                "Coverage envelopes over one shards JSON argument: per-language and per-shard ratios travel with their denominators and an overstating shard is refused",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a shards array of {name, repo, language, files, covered_files} rows; covered_files must not exceed files",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "coverage-envelope '{\"shards\":[{\"name\":\"core\",\"repo\":\"cli\",\"language\":\"rust\",\"files\":10,\"covered_files\":8}]}'",
                &["custody-grants"],
            );
            spec.slash.palette = Some("coverage-envelope <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "neural-symbolic-promotion",
                &["neural-symbolic-promotion"],
                "Neural-symbolic promotion gate over one claims JSON argument: a claim is promoted only on a named verifier's PROVEN verdict at that verifier's tier, never on its score; conflicting verdicts abstain",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a claims array of {claim_id, score, tombstoned, verdicts} rows; each verdict names a verifier, verdict (PROVEN, REFUTED or ABSTAIN), tier and resolution",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "neural-symbolic-promotion '{\"claims\":[{\"claim_id\":\"c1\",\"score\":0.9,\"verdicts\":[{\"verifier\":\"v1\",\"verdict\":\"PROVEN\",\"tier\":\"T2\",\"resolution\":\"settled\"}]}]}'",
                &["causal-tier-gate"],
            );
            spec.slash.palette = Some("neural-symbolic-promotion <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "twin-reconcile-gate",
                &["twin-reconcile-gate"],
                "Codebase digital-twin missed-event gate over one JSON argument: a swept hash snapshot decides whether the twin may claim verified, naming every missed path on a downgrade",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a pinned_root string, a root_match boolean, observed and swept path-to-hash objects and an optional truncated flag",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "twin-reconcile-gate '{\"pinned_root\":\"h1\",\"root_match\":true,\"observed\":{\"a\":\"p1\"},\"swept\":{\"a\":\"p1\"}}'",
                &["neural-symbolic-promotion"],
            );
            spec.slash.palette = Some("twin-reconcile-gate <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "skill-evolution-gate",
                &["skill-evolution-gate"],
                "Skill-evolution promote/rollback gate over one JSON argument: a named human promotes, automation may only demote, and a rollback keeps the bad version in history",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a proposals array of {id, risk_class, shadow, replay_nonempty, counterevidence_open, proposer, promoter, attempted} rows and a rollbacks array of {from_digest, to_digest, actor, reason} rows",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "skill-evolution-gate '{\"proposals\":[{\"id\":\"p1\",\"risk_class\":\"evidence-repair\",\"shadow\":\"trialled\",\"replay_nonempty\":true,\"counterevidence_open\":false,\"proposer\":\"alice\"}],\"rollbacks\":[]}'",
                &["twin-reconcile-gate"],
            );
            spec.slash.palette = Some("skill-evolution-gate <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "scip-tiers",
                &["scip-tiers"],
                "SCIP precision tiers over one JSON argument: only a compiler-grade import is labelled precise; a lexical source stays lexical and an unrecognised source is reported unknown",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a sources array of strings, a single source string, or a bare array of source strings",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "scip-tiers '{\"sources\":[\"scip-index\",\"lexical-fallback\"]}'",
                &["neural-symbolic"],
            );
            spec.slash.palette = Some("scip-tiers <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "skill-evolution",
                &["skill-evolution"],
                "Skill-evolution precision core over one JSON argument: per-skill precision carries its denominator, low-precision skills are named, and a rollback keeps the prior version",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a uses array of {skill, correct} rows and an optional history array of version strings",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "skill-evolution '{\"uses\":[{\"skill\":\"review\",\"correct\":true}],\"history\":[\"v1\",\"v2\"]}'",
                &["skill-evolution-gate"],
            );
            spec.slash.palette = Some("skill-evolution <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "synthetic-personas",
                &["synthetic-personas"],
                "Synthetic personas over one JSON argument: a labelled persona renders text with a synthetic marker and a real person id is refused",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a persona id and label (flat or nested under persona) plus an optional text, message or body to render",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "synthetic-personas '{\"id\":\"reviewer\",\"label\":\"Synthetic reviewer\"}'",
                &["console-correctness"],
            );
            spec.slash.palette = Some("synthetic-personas <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "console-correctness",
                &["console-correctness"],
                "Console correctness over one JSON argument: transcript visibility and the switch-org decision are recorded in an audit read with an explicit allow or deny",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with route_responds, cli_responds, role and target_private_to_role fields",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "console-correctness '{\"route_responds\":true,\"cli_responds\":true,\"role\":\"viewer\",\"target_private_to_role\":false}'",
                &["synthetic-personas"],
            );
            spec.slash.palette = Some("console-correctness <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "neural-symbolic",
                &["neural-symbolic"],
                "Neural-symbolic promotion core over one JSON argument: only a verified edge is promoted; an unverified score alone is blocked with its reason",
                vec![
                    ParamSpec::json(
                        "input",
                        "JSON object with an edges array of {from, to, score, verified} rows",
                    )
                    .positional(0),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "neural-symbolic '{\"edges\":[{\"from\":\"a\",\"to\":\"b\",\"score\":0.9,\"verified\":true}]}'",
                &["scip-tiers"],
            );
            spec.slash.palette = Some("neural-symbolic <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "offboarding-capsule",
                &["offboarding-capsule"],
                "Offboarding capsule over one JSON argument: a seal names its owner and items, and a revival restores only for the matching reviver",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an op of seal (owner and items string array) or revive (reviver and a capsule object)",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "offboarding-capsule '{\"op\":\"seal\",\"owner\":\"alice\",\"items\":[\"doc\"]}'",
                &["quarantine-service"],
            );
            spec.slash.palette = Some("offboarding-capsule <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "quarantine-service",
                &["quarantine-service"],
                "Quarantine service over one JSON argument: local scores gate hosted scores before they propagate, with a verdict per key",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with local and hosted arrays of [key, score] pairs and an optional action of evaluate",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "quarantine-service '{\"local\":[[\"a\",0.1]],\"hosted\":[[\"a\",0.9]]}'",
                &["offboarding-capsule"],
            );
            spec.slash.palette = Some("quarantine-service <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "reference-architecture",
                &["reference-architecture"],
                "Reference architecture drift over one JSON argument: documented claims are checked against shipped lanes and every gap is named",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with claims and lanes matrices of {name, shipped} rows or [name, boolean] pairs",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "reference-architecture '{\"claims\":[[\"docs\",true]],\"lanes\":[[\"docs\",true]]}'",
                &["neural-symbolic"],
            );
            spec.slash.palette = Some("reference-architecture <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "causal-tier-gate",
                &["causal-tier-gate"],
                "Causal tier-and-backtest gate over one JSON argument: tiers come from evidence flags, never a fused confidence value, and blind backtest agreement travels with its denominator",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a candidates array of {id, in_window, cochange, typed_path, confounders_run, open_confounders, intervention_run, flipped, placebo_nonflip, confidence} rows and a backtest array of {case, top_path, accepted_fix} rows",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "causal-tier-gate '{\"candidates\":[{\"id\":\"c1\",\"in_window\":true,\"cochange\":true,\"typed_path\":true,\"confounders_run\":true,\"open_confounders\":0,\"intervention_run\":true,\"flipped\":true,\"placebo_nonflip\":true,\"confidence\":0.9}],\"backtest\":[{\"case\":\"b1\",\"top_path\":\"c1\",\"accepted_fix\":\"c1\"}]}'",
                &["skill-evolution-gate"],
            );
            spec.slash.palette = Some("causal-tier-gate <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "install-gate",
                &["install-gate"],
                "Install-onboarding gate over one artifacts JSON argument: every artifact must be signed; one unsigned name refuses the whole set and an empty set stays empty",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an artifacts array of {name, signed} rows; a missing or malformed field is named on refusal",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "install-gate '{\"artifacts\":[{\"name\":\"binary\",\"signed\":true}]}'",
                &["update-policy"],
            );
            spec.slash.palette = Some("install-gate <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "help-dedupe",
                &["help-dedupe"],
                "Help build-once dedupe over one rows JSON argument: one row per id, repeated identical text folded, conflicting text refused by name",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a rows array of {id, text} rows; an empty input builds nothing and claims no duplicates",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "help-dedupe '{\"rows\":[{\"id\":\"session\",\"text\":\"open a session\"}]}'",
                &["help-discovery"],
            );
            spec.slash.palette = Some("help-dedupe <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "key-source",
                &["key-source"],
                "Key-source precedence over one sources JSON argument: the first present source with a non-empty value is selected; presence without a value is refused by name",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a sources array of {name, present, value} rows in read order; value is a string or null",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "key-source '{\"sources\":[{\"name\":\"env\",\"present\":true,\"value\":\"example\"}]}'",
                &["config-layers"],
            );
            spec.slash.palette = Some("key-source <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "semantic-diff",
                &["semantic-diff"],
                "Offline semantic-diff kernel over one snapshots JSON argument: a bounded, I/O-free recomputation over two caller-supplied snapshots; not the full diff subsystem or a pilot gate",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with base and head snapshot objects, each carrying a symbols array and an optional precision label",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "semantic-diff '{\"base\":{\"symbols\":[]},\"head\":{\"symbols\":[]}}'",
                &[],
            );
            spec.slash.palette = Some("semantic-diff <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "receipt-artifacts",
                &["receipt-artifacts"],
                "Shareable receipt-artefact kernel over one JSON argument: bounded mint/verify of a labelled packet with a recomputable digest; not the full receipt subsystem or a pilot gate",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an action of mint or verify, a body value, an optional label, and packet_digest when verifying",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "receipt-artifacts '{\"action\":\"mint\",\"label\":\"change-1\",\"body\":{\"commit\":\"abc123\"}}'",
                &[],
            );
            spec.slash.palette = Some("receipt-artifacts <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "sync-v2",
                &["sync-v2"],
                "Sync-v2 decision kernel over one replay JSON argument: bounded, I/O-free replay of reservations and commits; not the full sync transport or a pilot gate",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a state object of head, quota_remaining and reservations, plus an ordered events array",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "sync-v2 '{\"state\":{\"head\":0,\"quota_remaining\":10,\"reservations\":[]},\"events\":[]}'",
                &[],
            );
            spec.slash.palette = Some("sync-v2 <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "blast-radius-v2",
                &["blast-radius-v2"],
                "Blast-radius v2 kernel over one edges JSON argument: bounded reverse reachability over caller-supplied evidenced edges; not the full index-backed subsystem or a pilot gate",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with a target, an optional depth, and an edges array of id/source/target/kind/evidence rows",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "blast-radius-v2 '{\"target\":\"sym\",\"depth\":1,\"edges\":[]}'",
                &[],
            );
            spec.slash.palette = Some("blast-radius-v2 <JSON>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "release-signature",
                &["release-signature"],
                "Release-verification kernel over one attestations JSON argument: bounded, I/O-free fail-closed decisions; not the full release gate or a pilot gate",
                vec![ParamSpec::json(
                    "input",
                    "JSON object with an artifacts array of name/digest/signature_valid/digest_matches rows, plus optional previous_versions and rollback_to",
                )
                .positional(0)],
                DangerLevel::Safe,
                AuthLevel::None,
                "release-signature '{\"artifacts\":[],\"previous_versions\":[],\"rollback_to\":\"\"}'",
                &[],
            );
            spec.slash.palette = Some("release-signature <JSON>".into());
            spec
        },
    ];
    builder = builder.commands(hidden_verbs).unwrap();
    builder.apply_public_surface()
}

/// One cloud-admin row: every field the surface shares, in one place.
///
/// Eight parameters is the shape of the data — id, path, description, params,
/// danger, auth, one example and its siblings — and a struct here would only
/// move the same names to a call site. The table below reads better as rows.
#[allow(clippy::too_many_arguments)]
fn cloud_spec(
    id: &str,
    path: &[&str],
    description: &str,
    params: Vec<ParamSpec>,
    danger: DangerLevel,
    auth: AuthLevel,
    example: &str,
    related: &[&str],
) -> CommandSpec {
    let category = path.first().copied().unwrap_or("cloud").to_string();
    CommandSpec {
        id: id.into(),
        cli_path: path.iter().map(|word| (*word).to_string()).collect(),
        slash: SlashSpec {
            name: path.last().copied().unwrap_or(id).to_string(),
            palette: None,
            description: description.into(),
            long_description: None,
            params,
            overlay: if danger == DangerLevel::Destructive {
                OverlayType::Confirm
            } else {
                OverlayType::None
            },
            danger,
            auth,
            profile: None,
            categories: vec![category.clone()],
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
        tags: vec![category],
        related: related.iter().map(|word| (*word).to_string()).collect(),
    }
}

/// A flag that takes a whole number and has no default: absent is not zero.
fn integer_flag(name: &str, description: &str) -> ParamSpec {
    ParamSpec {
        name: name.into(),
        description: description.into(),
        param_type: ParamType::Integer {
            min: Some(1),
            max: None,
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
    }
}

/// Helper: optional integer parameter.
pub trait ParamSpecIntegerExt {
    /// An optional integer argument that defaults to `default`.
    fn integer_opt(
        name: impl Into<String>,
        description: impl Into<String>,
        default: usize,
    ) -> ParamSpec;
}

impl ParamSpecIntegerExt for ParamSpec {
    fn integer_opt(
        name: impl Into<String>,
        description: impl Into<String>,
        default: usize,
    ) -> ParamSpec {
        ParamSpec {
            name: name.into(),
            description: description.into(),
            param_type: ParamType::Integer {
                min: None,
                max: None,
            },
            required: false,
            default: Some(serde_json::Value::Number(default.into())),
            short: None,
            long: None,
            env: None,
            positional: false,
            position: None,
            hidden: false,
            deprecated: None,
        }
    }
}

/// Helper: optional JSON parameter.
pub trait ParamSpecJsonOptExt {
    /// An optional argument holding a JSON object.
    fn json_opt(name: impl Into<String>, description: impl Into<String>) -> ParamSpec;
}

impl ParamSpecJsonOptExt for ParamSpec {
    fn json_opt(name: impl Into<String>, description: impl Into<String>) -> ParamSpec {
        ParamSpec {
            name: name.into(),
            description: description.into(),
            param_type: ParamType::Json,
            required: false,
            default: Some(serde_json::json!({})),
            short: None,
            long: None,
            env: None,
            positional: false,
            position: None,
            hidden: false,
            deprecated: None,
        }
    }
}
