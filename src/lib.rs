//! `memnoth` — one binary for the whole local product.
//!
//! | Surface | What it is |
//! |---|---|
//! | [`tui`] | the session: transcript, vault context and graph state in one screen |
//! | [`vault`] | the temporal vault — facts with the date they became true, corrections kept |
//! | [`kg`] | the code graph — symbols, references, impact |
//! | [`mcp`] | the MCP server and the clients registered against it |
//! | [`provider`] | the model a turn runs against, with the two stores as tools |
//! | [`doctor`] | which of the above is actually wired on this machine |
//!
//! Two rules hold the binary together:
//!
//! * **One dispatcher.** [`commands::execute`] answers every verb; the TUI calls
//!   it for its slash commands, so `memnoth kg status` and `/kg status` cannot
//!   drift.
//! * **One answer, two renderings.** Every verb returns an [`output::Outcome`]
//!   with text for a person and JSON for a program — the same JSON shape the
//!   MCP tool returns, which is the documented promise.
//!
//! The binary never fabricates an answer. When a component is absent from this
//! build (the MCP server crate is not published here; embeddings are not built),
//! the verb says so by name instead of returning an empty list that reads as
//! "nothing found".

pub mod agent_mcp;
pub mod agents;
pub mod allowlist_export;
pub mod ask;
pub mod audience_kid;
pub mod audit_cmd;
pub mod auth;
pub mod auto_review;
pub mod automation;
pub mod cli;
pub mod demo;
pub use context::{AppContext, Config, DEFAULT_MCP_URL, DEFAULT_PROFILE};
pub mod acp;
pub mod bench;
pub mod bench_display;
pub mod bench_handoff;
pub mod bench_kg;
pub mod bench_lme;
pub mod bench_locomo_artifact;
pub mod bench_mcp;
pub mod bench_mts;
pub mod bench_official;
pub mod bench_proof;
pub mod bench_repoqa;
pub mod bench_stats;
pub mod bench_trs;
pub mod billing;
pub mod budget;
pub mod capability_receipt;
pub mod cd;
pub mod checkpoint;
pub mod cloud;
pub mod commands;
pub mod commit_msg;
pub mod compaction_loss;
pub mod completion;
pub mod completion_parity;
pub mod components;
pub mod confidence_calibration;
pub mod config_cmd;
pub mod connect;
pub mod context;
pub mod context_compile;
pub mod context_loader;
pub mod context_verify;
pub mod counterfactual;
pub mod custody_badges;
pub mod decision_point;
pub mod docs;
pub mod doctor;
pub mod edit;
pub mod env_file;
pub mod evidence_links;
pub mod expert_routing;
pub mod extension;
pub mod extension_commands;
pub mod external_import;
pub mod feedback;
pub mod glossary;
pub mod goals;
pub mod grants;
#[cfg(feature = "graph-compression")]
pub mod graph_compression;
pub mod graph_query;
pub mod harness_compat_matrix;
pub mod http_fallback;
pub mod import_roundtrip;
pub mod incremental_index;
pub mod keys;
pub mod kg;
pub mod leaf_parity;
pub mod mcp;
pub mod mode;
pub mod model_stamp;
pub mod motion;
pub mod net_guard;
pub mod open;
pub mod org;
pub mod outcome_learning;
pub mod output;
pub mod pdf_text;
pub mod policy_decide;
pub mod policy_engine;
pub mod prefetch;
pub mod project_template;
pub mod projects;
pub mod provider;
pub mod provider_plans;
pub mod provider_stream;
pub mod receipt;
pub mod remedy_table;
pub mod report;
pub mod retrieval_experiments;
pub mod sandbox;
pub mod sandbox_corpus;
pub mod startup_trace;
pub mod stats;
pub mod stdio_only;

pub mod project_graph_sync;
pub mod serve;
pub mod session;
pub mod session_cmd;
pub mod settled_evidence;
pub mod setup;
pub mod symbol_conformance;
pub mod sync;
pub mod sync_conflicts;
pub mod sync_crypto;
pub mod sync_engine;
pub mod team;
pub mod team_pack;
pub mod team_routing_check;
pub mod teams;
pub mod telemetry;
pub mod trust;
pub mod tui;
pub mod update_cmd;
pub mod vault;
pub mod watch;
pub mod watchdog;
pub mod web_research;
pub mod worktree;
use anyhow::Context;
use clap::FromArgMatches;
use cli::{Cli, Verb};
use memnoth_command::build_p0_registry;
use memnoth_harness_api::{ApiEvent, ApiRequest, ClientFrame, ServerFrame};
use memnoth_transport::Stream;
use net_guard::strip_proxy_env;
use output::ErrorOutcome;
use std::collections::HashSet;
use std::io::IsTerminal;
use std::process::ExitCode;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
/// Parse the command line, run it, and turn the outcome into an exit code.
///
/// `main` is this call and nothing else: printing, JSON envelopes and exit codes
/// all live here so the TUI and the CLI cannot disagree about what a failure
/// looks like.
pub fn run() -> ExitCode {
    // Strip proxy environment variables before anything touches the network, so an
    // attacker-controlled proxy cannot steer an outbound request at an internal
    // address.
    strip_proxy_env();
    // `env_file::load()` used to run here. It now runs after the workspace
    // trust decision below: a cloned repository must not be able to set a
    // variable for this process merely by being the working directory.

    // Parse before doing anything else that costs time. `Command::get_matches`
    // handles clap's built-in `--version` / `--help` (and bad arguments) by
    // printing and exiting inside the parser, so `mn --version` never pays for
    // a tokio runtime, a socket probe, registry validation or an AppContext.
    // Building the clap tree once and reusing it for the parity check also
    // removes a second full tree build on every launch.
    let cmd = cli::root_command();
    let matches = cmd.clone().get_matches();
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
    // Registry validation: every `Verb` variant clap parses must exist as a
    // row in the command registry, and every registry row must name a verb
    // clap parses. A mismatch exits non-zero before any command runs.
    let code = validate_registry(&cmd, &cli);
    if code != ExitCode::SUCCESS {
        return code;
    }

    // Harness API wire: open the socket, say hello, and handle the reply.
    // This used to run *before* parsing, so even `mn --version` created a tokio
    // runtime and tried the socket. It is now after the parse and is skipped
    // entirely for verbs that never run a model/tool turn. The harness socket
    // is optional: an editor or a driver may have one open, and a plain `mn
    // ask` has none. A refused connection is the normal case, not a reason to
    // stop before the verb runs.
    let _harness = if needs_harness(cli.verb.as_ref()) {
        tokio::runtime::Runtime::new()
            .context("harness runtime")
            .and_then(|rt| {
                rt.block_on(async {
                    let stream = Stream::connect(memnoth_harness_api::api_socket_path())
                        .await
                        .context("connect harness socket")?;
                    let (mut reader, mut writer) = stream.into_split();
                    let frame = ClientFrame::new(
                        1,
                        ApiRequest::Hello {
                            min_version: memnoth_harness_api::API_VERSION_MAJOR,
                            max_version: memnoth_harness_api::API_VERSION_MAJOR,
                            client: "memnoth-cli".to_string(),
                        },
                    );
                    let payload = serde_json::to_string(&frame)?;
                    writer.write_all(payload.as_bytes()).await?;
                    writer.write_all(b"\n").await?;
                    writer.flush().await?;
                    let mut line = String::new();
                    reader.read_line(&mut line).await?;
                    let reply: ServerFrame = serde_json::from_str(&line)?;
                    match reply.event {
                        ApiEvent::HelloOk { .. } | ApiEvent::Ok => Ok(()),
                        ApiEvent::Error { code, message } => {
                            anyhow::bail!("harness hello failed: {code:?} {message}")
                        }
                        other => anyhow::bail!("unexpected reply to hello: {:?}", other),
                    }
                })
            })
            .ok()
    } else {
        None
    };

    // Workspace trust comes before `.env`, the graph, `AGENTS.md`, the sandbox
    // policy, hooks or MCP configuration. `--trust-folder` allows this run and
    // writes nothing; without a terminal the answer is no.
    let mut trust_passed = false;
    if needs_trust(cli.verb.as_ref()) {
        let root = cli
            .root
            .clone()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        if let Err(error) = trust::check(&root, cli.trust_folder) {
            return fail(cli.json, &ErrorOutcome::from_anyhow(&error));
        }
        // `check` passed: either the folder was already trusted, the terminal
        // granted it, or `--trust-folder` allowed this one run. All three are
        // "trust passed" for the `.env` gate below.
        trust_passed = true;
    }
    // After the trust decision, never before — and only when it passed. A verb
    // that needs no trust (`doctor`, `auth`, `version`, …) never reads the
    // working folder's `.env`: `doctor` in a cloned folder must report the
    // real home, not the `MEMNOTH_HOME` that folder's `.env` names. The
    // denylist in `env_file` is the second wall for trusted folders.
    if env_load_allowed(trust_passed) {
        env_file::load();
    }

    let json = cli.json;
    let ctx = match AppContext::new(&cli) {
        Ok(ctx) => ctx,
        Err(err) => return fail(json, &ErrorOutcome::from_anyhow(&err)),
    };

    // A terminal gets the screen; a pipe or `--json` gets the line. Without this
    // split, `memnoth` alone printed one sentence and exited, so the product's
    // whole face was unreachable.
    let interactive = !json && std::io::stdout().is_terminal();
    let session_name = match (&cli.verb, &cli.resume) {
        (Some(Verb::Session(args)), _) => match &args.action {
            cli::SessionCommand::Start(start) => start
                .resume
                .clone()
                .or_else(|| start.name.clone())
                .unwrap_or_else(|| crate::session::DEFAULT_SESSION.to_string()),
            _ => crate::session::DEFAULT_SESSION.to_string(),
        },
        (None, Some(name)) => name.clone(),
        (None, None) => crate::session::DEFAULT_SESSION.to_string(),
        _ => crate::session::DEFAULT_SESSION.to_string(),
    };

    // Every interactive launch opens on the brief, `--resume NAME` included:
    // naming a session chooses which conversation sits behind the brief, it does
    // not skip the screen. No invocation may land a person in the middle of last
    // Tuesday's transcript as their first frame; `esc` is the way in.
    // `mn onboarding` is the same terminal one screen further: the tour opens
    // over the brief, so the way out of it is still a session. In a pipe or
    // with `--json` there is nothing to draw, and the verb keeps its honest
    // "no text form" answer there.
    let tour = matches!(cli.verb, Some(Verb::Onboarding));
    if interactive && (tour || matches!(cli.verb, None | Some(Verb::Session(_)))) {
        let result = if tour {
            tui::run_tour(&ctx, &session_name)
        } else {
            tui::run(&ctx, &session_name)
        };
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => fail(false, &ErrorOutcome::from_anyhow(&err)),
        };
    }

    if let Some(verb) = cli.verb {
        // A download bar belongs to a person's terminal. The TUI calls
        // `commands::execute` directly and never enables this, so an update
        // started from `/update` cannot paint over the alternate screen.
        memnoth_update::set_progress(std::io::IsTerminal::is_terminal(&std::io::stderr()));
        match commands::execute(&ctx, &verb) {
            Ok(outcome) => {
                output::emit(json, &outcome);
                // A person who only uses the shell would never hear about a
                // release otherwise: the TUI notice lives on its home screen.
                // The day-long cache means this asks at most once a day, and
                // never on a pipe, a JSON envelope, or a version verb.
                if update_cmd::wants_shell_notice(&verb, interactive, json)
                    && let Some(notice) =
                        update_cmd::passive_notice(memnoth_update::Channel::Stable)
                {
                    eprintln!("memnoth: {}", notice.text());
                }
                if matches!(
                    verb,
                    Verb::Kg(cli::KgArgs {
                        action: cli::KgCommand::Index { .. }
                    })
                ) {
                    report::flush(std::time::Duration::from_secs(3));
                }
                ExitCode::from(outcome.exit_code)
            }
            Err(err) => fail(json, &err),
        }
    } else {
        run_session(&ctx, &cli, json)
    }
}

fn run_session(ctx: &AppContext, cli: &Cli, json: bool) -> ExitCode {
    let verb = Verb::Session(crate::cli::SessionArgs {
        action: crate::cli::SessionCommand::Start(crate::cli::StartArgs {
            name: if cli.resume.is_some() {
                None
            } else {
                Some(cli.session_name())
            },
            resume: None,
            model: None,
        }),
    });
    match commands::execute(ctx, &verb) {
        Ok(outcome) => {
            output::emit(json, &outcome);
            ExitCode::from(outcome.exit_code)
        }
        Err(err) => fail(json, &err),
    }
}

/// Whether this invocation can emit harness API events and therefore needs the
/// optional socket handshake. Pure-output verbs never do, so they must not pay
/// for a tokio runtime and a connection attempt on every launch.
fn needs_harness(verb: Option<&Verb>) -> bool {
    !matches!(
        verb,
        Some(
            Verb::Version(_)
                | Verb::Help(_)
                | Verb::Completion(_)
                | Verb::Schema(_)
                | Verb::Watchdog(_)
                | Verb::HarnessCompatMatrix(_),
        )
    )
}

/// Whether this invocation reads the project before it can answer.
///
/// The rest — `doctor`, `trust`, `auth`, `version`, `completion`, `update`,
/// `config` — reads only `~/.memnoth` and may run in any folder.
fn needs_trust(verb: Option<&Verb>) -> bool {
    match verb {
        None => true,
        Some(verb) => matches!(
            verb,
            // `mn onboarding` opens a session with the tour on top of it, so it
            // reads the folder exactly like one and needs the same answer first.
            Verb::Session(_)
                | Verb::Onboarding
                | Verb::Ask(_)
                | Verb::Kg(_)
                | Verb::Mcp(_)
                | Verb::Open(_)
                | Verb::Serve(_)
                | Verb::Watch(_)
                | Verb::Batch(_)
                | Verb::Parallel(_)
                | Verb::Worktree(_)
                | Verb::Agents(_)
                | Verb::Automation(_)
                | Verb::Setup(_)
                // Session-adjacent verbs run a turn against the folder's
                // vault/session state exactly like `ask` does, so they need
                // the same trust answer before anything reads the project.
                | Verb::Btw(_)
                | Verb::Compact(_)
                | Verb::Recap
                | Verb::Delegate(_)
                | Verb::Incognito(_)
        ),
    }
}

/// Whether the project `.env` may be read on this run: only after the trust
/// decision passed (including a one-run `--trust-folder`). Kept as a named
/// predicate so the gate is testable without launching the binary.
fn env_load_allowed(trust_passed: bool) -> bool {
    trust_passed
}

fn fail(json: bool, error: &ErrorOutcome) -> ExitCode {
    // The versioned envelope is opt-in: changing the default wire shape would
    // break every script that already parses `error` as a string. Set
    // MEMNOTH_ERROR_ENVELOPE=v1 to get the stable-code envelope on stderr.
    let versioned = std::env::var("MEMNOTH_ERROR_ENVELOPE")
        .ok()
        .is_some_and(|value| value.eq_ignore_ascii_case("v1"));
    if versioned {
        output::emit_error_envelope(json, error);
        let code = error
            .error_code()
            .unwrap_or_else(|| output::ErrorCode::from_exit_code(error.code));
        return ExitCode::from(output::exit_code_for(code) as u8);
    }
    output::emit_error(json, error);
    ExitCode::from(error.code)
}
/// Validate that every `Verb` variant clap parses has a row in the command
/// registry, and every registry row names a verb clap parses. Exit non-zero
/// on mismatch.
fn validate_registry(cmd: &clap::Command, _cli: &Cli) -> ExitCode {
    let parsed: HashSet<String> = cmd
        .get_subcommands()
        .map(|verb| verb.get_name().to_string())
        .collect();

    let registry = build_p0_registry().build();
    let registered: HashSet<String> = registry
        .all()
        .filter_map(|spec| spec.cli_path.first().cloned())
        .collect();

    let missing: Vec<&String> = parsed
        .iter()
        .filter(|verb| !registered.contains(*verb))
        .collect();
    let stray: Vec<&String> = registered
        .iter()
        .filter(|verb| !parsed.contains(*verb))
        .collect();

    if missing.is_empty() && stray.is_empty() {
        return ExitCode::SUCCESS;
    }

    if !missing.is_empty() {
        eprintln!("registry mismatch: these verbs parse but have no CommandSpec row: {missing:?}");
    }
    if !stray.is_empty() {
        eprintln!("registry mismatch: these registry rows name no verb in src/cli.rs: {stray:?}");
    }
    ExitCode::from(1)
}

pub mod lsp_diag;

#[cfg(test)]
mod startup_tests {
    use super::*;
    use clap::error::ErrorKind;
    use clap::{CommandFactory, Parser};

    /// The clap tree is deep enough that building and dropping it can exceed
    /// libtest's default thread stack. Run these tests on a 32 MiB stack so a
    /// parser/registry parity check is not a stack-size lottery in CI.
    fn with_large_stack<F: FnOnce() + Send + 'static>(body: F) {
        std::thread::Builder::new()
            .stack_size(32 * 1024 * 1024)
            .spawn(body)
            .expect("spawn large-stack startup test")
            .join()
            .expect("startup test panicked");
    }

    /// `mn --version` is clap's built-in flag. It must be answered inside the
    /// parser, which is what lets it skip the harness runtime, the registry
    /// check and AppContext entirely. `mn version` is a real verb and goes
    /// through the dispatcher.
    #[test]
    fn version_flag_is_answered_by_the_parser_before_any_startup_work() {
        with_large_stack(|| {
            let error =
                Cli::try_parse_from(["mn", "--version"]).expect_err("clap prints and exits");
            assert_eq!(error.kind(), ErrorKind::DisplayVersion);

            let parsed = Cli::try_parse_from(["mn", "version"]).expect("the verb still parses");
            assert!(matches!(parsed.verb, Some(Verb::Version(_))));
        });
    }

    /// The clap tree is built once in `run` and reused for the parity check.
    /// `get_matches` on a clone must still yield the same verb surface.
    #[test]
    fn one_clap_tree_answers_both_parse_and_registry_validation() {
        with_large_stack(|| {
            let cmd = Cli::command();
            let matches = cmd.clone().get_matches_from(["mn", "doctor"]);
            let cli = Cli::from_arg_matches(&matches).expect("doctor parses");
            assert!(matches!(cli.verb, Some(Verb::Doctor(_))));
            assert_eq!(validate_registry(&cmd, &cli), ExitCode::SUCCESS);
        });
    }

    #[test]
    fn turn_running_verbs_need_trust_so_their_dotenv_is_gated() {
        with_large_stack(|| {
            for args in [
                vec!["mn", "btw", "why?"],
                vec!["mn", "compact"],
                vec!["mn", "recap"],
                vec!["mn", "delegate", "scout", "look"],
            ] {
                let cli = Cli::try_parse_from(args.clone()).expect("verb parses");
                assert!(needs_trust(cli.verb.as_ref()), "{args:?} must need trust");
            }
            // `doctor` reads only ~/.memnoth: it must need no trust, and therefore
            // (see env_load_allowed) must never load a cloned folder's `.env`.
            let doctor = Cli::try_parse_from(["mn", "doctor"]).expect("doctor parses");
            assert!(!needs_trust(doctor.verb.as_ref()));
            assert!(!env_load_allowed(false));
            assert!(env_load_allowed(true));
        });
    }

    #[test]
    fn pure_output_verbs_skip_the_harness_handshake() {
        with_large_stack(|| {
            for args in [
                vec!["mn", "version"],
                vec!["mn", "help"],
                vec!["mn", "completion", "show"],
                vec!["mn", "schema"],
                vec!["mn", "watchdog", "--id", "vault-rot"],
            ] {
                let cli = Cli::try_parse_from(args).expect("verb parses");
                assert!(!needs_harness(cli.verb.as_ref()));
            }
            for args in [vec!["mn"], vec!["mn", "ask", "hi"], vec!["mn", "doctor"]] {
                let cli = Cli::try_parse_from(args).expect("verb parses");
                assert!(needs_harness(cli.verb.as_ref()));
            }
        });
    }
}

// Feature tranche modules (audited, receipt-tested)
// Feature tranche modules (crate root for public API + test imports)
pub mod audit_export;
pub mod auto_wiki;
pub mod bench_display_verb;
pub mod benchmark_arena;
pub mod bitemporal_proof;
pub mod bitemporal_proof_verb;
pub mod calibration_verb;
pub mod catalogue_entry;
pub mod catalogue_probe;
pub mod consent_receipts;
pub mod context_access_audit;
pub mod context_compile_verb;
pub mod context_verify_verb;
pub mod counterfactual_verb;
pub mod cross_host_namespace;
pub mod delegation_provenance;
pub mod deletion_certificate;
pub mod dual_harness;
pub mod enabled_emission;
pub mod env_file_verb;
pub mod evidence_links_verb;
pub mod evidence_room;
pub mod exit_ramp_import;
pub mod expert_routing_verb;
pub mod forget_proof;
pub mod freshness;
pub mod glossary_verb;
pub mod guest_sharing;
pub mod harness_compat_matrix_verb;
pub mod host_recipes;
pub mod incognito;
pub mod incognito_report;
pub mod incremental_index_wire;
pub mod local_mcp_scan;
pub mod no_token_tax;
pub mod onboarding_proved;
pub mod org_hierarchy;
pub mod pack_passport;
pub mod pack_passport_verb;
pub mod pin_hash;
pub mod prefetch_verb;
pub mod proof_tours;
pub mod registry_listings;
pub mod retrieval_experiments_verb;
pub mod review_inbox;
pub mod schema_lint;
pub mod schema_tax;
pub mod server_budgets;
pub mod symbol_conformance_verb;
pub mod sync_conflicts_verb;
pub mod team_context_search;
pub mod team_mcp_registry;
pub mod team_pack_verb;
pub mod team_rules;
pub mod timeout_policy;
pub mod usage_analytics;
pub mod v2_fields;
pub mod verified_expiry;
pub mod watchdog_verb;
pub mod zero_charge;

// Wave-6 feature tranche (receipt-tested modules)
// Wave-6 tranche real wiring (F05/F07/F47/F48/F49)
pub mod customer_isolation;
pub mod epistemic_calibration;
pub mod meeting_to_memory;
pub mod memory_forensics;
pub mod partner_federation_core;
// Wave-6 tranche real wiring (F109/F112/F114/F116)
pub mod ambient_consent;
pub mod antibiotics;
pub mod apprenticeship;
pub mod approval_tiers_core;
pub mod branch_tournaments;
pub mod branch_tournaments_verb;
pub mod breaking_oracle;
pub mod capability_auctions;
pub mod change_simulation;
pub mod consolidation_scheduler;
pub mod dead_resurrection;
pub mod deprecation_radar;
pub mod dreaming;
pub mod drift_alarms;
pub mod fleet_kernel;
pub mod hook_scrub_core;
pub mod incident_commander;
pub mod market_maker;
pub mod mcp_firewall;
pub mod oauth_grant_core;
pub mod overnight_shifts;
pub mod ownership_inference;
pub mod parcel_shipping;
pub mod profile_caps_core;
pub mod provenance_chain;
pub mod rehearsals;
pub mod review_jury;
pub mod self_healing_graph;
pub mod temporal_distill;
pub mod tool_chaos;
pub mod tool_genome;
pub mod tool_negotiation;
pub mod tool_repair;
pub mod tool_roaming;
pub mod world_models;
pub mod world_models_verb;

// Feature tranche modules (second wave)
pub mod acp_handshake;
pub mod airgapped_vault;
pub mod backup_drills;
pub mod calls_left;
pub mod causal_discovery;
pub mod cliff_concierge;
pub mod cliff_identity_probe;
pub mod cline_writer;
pub mod cloud_ops;
pub mod community_governance;
pub mod comparison_pages;
pub mod console_correctness;
pub mod continue_block;
pub mod contradictions;
pub mod corruption_fixture;
pub mod cost_autopilot;
pub mod cross_editor_twin;
pub mod customer_bundles;
pub mod data_trusts;
pub mod decision_lineage;
pub mod delegation_doors;
pub mod digital_twin;
pub mod docker_import_plan;
pub mod docs_drift;
pub mod docs_mcp;
pub mod education_licensing;
pub mod egress_redactor;
pub mod embed_generator;
pub mod env_contract;
pub mod error_envelope;
pub mod eval_ops;
pub mod evidence_packs;
pub mod focus_contract;
pub mod frame_scheduling;
pub mod goose_writer;
pub mod governance_addon;
pub mod governed_defaults;
pub mod graph_time_machine;
pub mod gtm_programmes;
pub mod headless_registration;
pub mod health_tiers;
pub mod help_discovery;
pub mod hook_contract;
pub mod hook_matcher;
pub mod host_discovery;
pub mod host_templates;
pub mod input_editing;
pub mod integration_directory;
pub mod integrations;
pub mod jsonrpc_validate;
pub mod key_inheritance;
pub mod key_stack;
pub mod ledger;
pub mod legal_brand_ops;
pub mod local_custody;
pub mod local_wiki;
pub mod logs_pipeline;
pub mod lsp_tools;
pub mod mcps_frame;
pub mod meeting_memory;
pub mod memory_admin;
pub mod memory_api_pilots;
pub mod memory_compiler;
pub mod memory_dividends;
pub mod metrics_programme;
pub mod mission_board;
pub mod model_profiles;
pub mod monorepo_sharding;
pub mod nested_instructions;
pub mod neural_symbolic;
pub mod oauth_vault;
pub mod observability;
pub mod offboarding_capsule;
pub mod omp_config;
pub mod ops_rota;
pub mod origin_validation;
pub mod oss_boundary;
pub mod outcome_settlements;
pub mod pagination_follower;
pub mod partner_federation;
pub mod performance_leagues;
pub mod permission_class;
pub mod permission_retrieval;
pub mod pilot_programme;
pub mod pinned_packs;
pub mod plain_mode;
pub mod plan_mode;
pub mod presence_verify;
pub mod price_notice;
pub mod procurement_kit;
pub mod prompt_gating;
pub mod proof_summaries;
pub mod proposals_wall;
pub mod protocol_negotiation;
pub mod pty_budget;
pub mod push_approvals;
pub mod quarantine_service;
pub mod red_team;
pub mod reference_architecture;
pub mod regulatory_packs;
pub mod remembered_grants;
pub mod replay_pieces;
pub mod repomap_packing;
pub mod resumability;
pub mod review_bots;
pub mod routing_headers;
pub mod sampling_gate;
pub mod scip_tiers;
pub mod selective_disclosure;
pub mod services_delivery;
pub mod session_lifecycle;
pub mod shadow_git;
pub mod shared_dreaming_fleet;
pub mod shared_sessions;
pub mod shelf_diff;
pub mod skill_evolution;
pub mod skills_library;
pub mod sponsored_packs;
pub mod staged_restore;
pub mod startup_budget;
pub mod steering;
pub mod streaming_retry;
pub mod symbol_query_ir;
pub mod synthetic_personas;
pub mod tail_checkpoint;
pub mod tax_breakup;
pub mod team_completeness;
pub mod team_context_api;
pub mod telemetry_privacy;
pub mod template_gallery;
pub mod temporal_rectangle;
pub mod text_geometry;
pub mod theme_resolver;
pub mod token_budget;
pub mod toll_free_router;
pub mod tool_browser;
pub mod tool_class;
pub mod tool_discovery;
pub mod tool_filtering;
pub mod transcript_find;
pub mod trust_ops;
pub mod update_policy;
pub mod vault_inheritance;
pub mod version_skew;
pub mod white_label;
pub mod windows_quoting;
pub mod workspace_resolver;
pub mod worktree_spawn;
pub mod zk_lane_matrix;

// Tranche: hidden receipt verbs (built + standalone-tested modules)
pub mod confidential_gate;
pub mod config_layers;
pub mod config_migration;
pub mod connect_flow;
pub mod cross_host_receipts;
pub mod event_sync;
pub mod failure_recovery;
pub mod host_e2e_harness;
pub mod host_upgrade_matrix;
pub mod labor_marketplace;
pub mod mcp_diagnostics;
pub mod migration_provenance;
pub mod revision_guard;
pub mod session_lease;

// Live-host smoke, org-brain answers, orphan reaping and permissions drill.
pub mod live_host_smoke;
pub mod org_brain_answers;
pub mod orphan_reaper;
pub mod permissions_drill;

// Tranche: hidden receipt verbs (built + standalone-tested modules).
pub mod profile_intent;
pub mod sandbox_perms;
pub mod skill_discovery;
pub mod support_bundle;

// Wave-6 gate cores (built + standalone-tested modules).
pub mod charter_gate;
pub mod pack_closings;
pub mod pilot_receipts;
pub mod toll_refusal;

// Wave-6 receipt cores (built + standalone-tested modules).
pub mod capsule_seal;
pub mod lineage_timeline;
pub mod onboarding_ladder;
pub mod routing_consent;

// MC-26 — honest annotations and hints trust core.
pub mod annotations_hints_trust;

// Wave-6 receipt cores (built + standalone-tested modules).
// F118/F123/F132/F138 — real-wired hidden receipt verbs.
pub mod evidence_change_expiry;
pub mod metering_liability;
pub mod palette_honesty;
pub mod task_context_manifest;

// Wave-6 production-wired cores (built + standalone-tested modules).
pub mod claim_revision;
pub mod cost_grounding;
pub mod graph_sync_roundtrip;
pub mod index_exit_receipt;
pub mod transcript_visibility;
pub mod twin_receipt_parity;
pub mod watchdog_proposals;
pub mod wiki_citation_gate;

// Wave-6 F86/F87/F88/F89 — hidden receipt cores (built + standalone-tested).
pub mod memory_compile;
pub mod sandbox_red_team;
pub mod summary_proof;
pub mod teammate_persona;

// Wave-6 F63/F65/F68/F69 — hidden receipt cores (built + standalone-tested).
pub mod deadman_switch;
pub mod disclosure_proof;
pub mod evidence_pack;
pub mod poison_quarantine;

// Wave-6 F98/F104/F105/F107/F108 — hidden receipt cores (built + standalone-tested).
pub mod coverage_envelope;
pub mod custody_grants;
pub mod query_verb_unifier;
pub mod scip_separation;
pub mod scope_subscriptions;

// Wave-6 F82/F83/F84/F85 — hidden receipt cores (built + standalone-tested).
pub mod causal_tier_gate;
pub mod neural_symbolic_promotion;
pub mod skill_evolution_gate;
pub mod twin_reconcile_gate;

// Wave-6 HA-05/HA-12/HA-29 — hidden receipt cores (built + standalone-tested).
pub mod help_dedupe;
pub mod install_gate;
pub mod key_source;

// Wave-6 F16/F71/F117/F152/F161 — hidden receipt cores (built + standalone-tested).
// Bounded, I/O-free kernels: decision seams, not the full production subsystems.
pub mod blast_radius_v2;
pub mod receipt_artifacts;
pub mod release_signature;
pub mod semantic_diff;
pub mod sync_v2;

// Wave-6 P0-01..P0-04 — hidden receipt kernels (built + standalone-tested).
// CLI-side checkers over supplied evidence: not cloud enforcement, and not
// proof that any gate passed.
pub mod billing_authority;
pub mod claim_gate;
pub mod identity_denial;
pub mod mcp_audience;

// Wave-6 P0-05..P0-08 — hidden receipt kernels (built + standalone-tested).
// CLI-side checkers over supplied evidence: not cloud enforcement, and not
// proof that any gate passed.
pub mod credential_confinement_receipt;
pub mod device_approval_receipt;
pub mod scim_org_scope_receipt;
pub mod session_pk_receipt;

// Wave-6 P0-10..P0-12 and P0-16 — hidden receipt kernels (built + standalone-tested).
// CLI-side checkers over supplied evidence: not cloud enforcement, and not
// proof that any gate passed.
pub mod audit_dual_write_receipt;
pub mod erasure_receipt;
pub mod money_leak_receipt;
pub mod paid_window_receipt;

// Wave-6 F171 — bounded host-fixture gate over caller-supplied fixtures:
// an admissibility checker, NOT the full multi-host pilot proof.
pub mod host_fixture_gate;
