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

pub use agent::agent_mcp;
pub use agent::agents;
pub use agent::ask;
pub use agent::automation;
pub use evidence::audit_cmd;
pub use platform::auth;
pub mod cli;
pub use context::{AppContext, Config, DEFAULT_MCP_URL, DEFAULT_PROFILE};
pub use integrations::acp;
pub use platform::demo;
pub mod agent;
pub mod bench;
pub mod code;
pub mod evidence;
pub mod features;
pub mod integrations;
pub mod platform;
pub use bench::bench_display;
pub use bench::bench_handoff;
pub use bench::bench_kg;
pub use bench::bench_lme;
pub use bench::bench_locomo_artifact;
pub use bench::bench_mcp;
pub use bench::bench_mts;
pub use bench::bench_official;
pub use bench::bench_proof;
pub use bench::bench_repoqa;
pub use bench::bench_stats;
pub use bench::bench_trs;
pub use integrations::billing;
pub use integrations::budget;
pub use integrations::cloud;
pub use platform::cd;
pub use session::checkpoint;
pub mod commands;
pub use context::compaction_loss;
pub mod design_brief;
pub use features::confidence_calibration;
pub use integrations::connect;
pub use platform::commit_msg;
pub use platform::completion;
pub use platform::components;
pub use platform::config_cmd;
pub mod context;
pub use agent::edit;
pub use agent::goals;
#[cfg(feature = "graph-compression")]
pub use code::graph_compression;
pub use code::harness_compat_matrix;
pub use code::incremental_index;
pub use context::context_compile;
pub use context::context_verify;
pub use evidence::evidence_links;
pub use features::counterfactual;
pub use features::expert_routing;
pub use features::glossary;
pub use integrations::extension;
pub use integrations::extension_commands;
pub use integrations::external_import;
pub use integrations::feedback;
pub use platform::docs;
pub use platform::doctor;
pub use platform::env_file;
pub use platform::keys;
pub use team::grants;
pub mod kg;
pub mod mcp;
pub use agent::provider;
pub use agent::provider_stream;
pub use context::pdf_text;
pub use evidence::receipt;
pub use features::outcome_learning;
pub use features::policy_engine;
pub use features::retrieval_experiments;
pub use integrations::prefetch;
pub use integrations::projects;
pub use integrations::report;
pub use platform::mode;
pub use platform::motion;
pub use platform::net_guard;
pub use platform::open;
pub use platform::output;
pub use platform::sandbox;
pub use platform::stats;
pub use team::org;

pub use code::project_graph_sync;
pub use integrations::serve;
pub mod session;
pub use session::session_cmd;
pub mod setup;
pub use code::symbol_conformance;
pub mod sync;
pub use sync::sync_conflicts;
pub use sync::sync_crypto;
pub use sync::sync_engine;
pub mod team;
pub use platform::telemetry;
pub use platform::trust;
pub use team::team_pack;
pub use team::teams;
pub mod tui;
pub use platform::update_cmd;
pub mod vault;
use anyhow::Context;
use clap::FromArgMatches;
use cli::{Cli, Verb};
pub use code::worktree;
pub use features::web_research;
pub use integrations::watch;
pub use integrations::watchdog;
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
        harness_socket().and_then(|socket| {
            tokio::runtime::Runtime::new()
                .context("harness runtime")
                .and_then(|rt| {
                    rt.block_on(async {
                        let stream = Stream::connect(socket)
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
        })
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
        let explicit_resume = matches!((&cli.verb, &cli.resume), (None, Some(_)))
            || matches!(
                &cli.verb,
                Some(Verb::Session(args))
                    if matches!(&args.action, cli::SessionCommand::Start(start) if start.resume.is_some())
            );
        let result = if tour {
            tui::run_tour(&ctx, &session_name)
        } else if explicit_resume {
            tui::run_resume(&ctx, &session_name)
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

/// An explicitly configured harness address, if any. The default socket path is
/// derived from this process's own PID, so no other process can be listening
/// there; probing it on Windows adds a two-second TCP timeout to every command
/// for nothing. Only connect when a driver named a socket it is actually
/// serving.
fn explicit_harness_socket(value: Option<std::ffi::OsString>) -> Option<std::path::PathBuf> {
    value
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
}

fn harness_socket() -> Option<std::path::PathBuf> {
    explicit_harness_socket(std::env::var_os("MEMNOTH_API_SOCKET"))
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

pub use code::lsp_diag;

// Feature tranche modules (audited, receipt-tested)
// Feature tranche modules (crate root for public API + test imports)
pub use bench::bench_display_verb;
pub use code::exit_ramp_import;
pub use code::harness_compat_matrix_verb;
pub use code::incremental_index_wire;
pub use code::symbol_conformance_verb;
pub use context::context_access_audit;
pub use context::context_compile_verb;
pub use context::context_verify_verb;
pub use evidence::evidence_links_verb;
pub use evidence::forget_proof;
pub use features::counterfactual_verb;
pub use features::expert_routing_verb;
pub use features::glossary_verb;
pub use features::retrieval_experiments_verb;
pub use integrations::prefetch_verb;
pub use integrations::watchdog_verb;
pub use platform::env_file_verb;
pub use platform::incognito;
pub use sync::sync_conflicts_verb;
pub use team::team_context_search;
pub use team::team_pack_verb;

// Wave-6 feature tranche (receipt-tested modules)
// Wave-6 tranche real wiring (F05/F07/F47/F48/F49)
// Wave-6 tranche real wiring (F109/F112/F114/F116)
pub use features::dreaming;

// Feature tranche modules (second wave)
pub use agent::mission_board;
pub use agent::model_profiles;
pub use code::cross_editor_twin;
pub use code::monorepo_sharding;
pub use code::symbol_query_ir;
pub use context::local_wiki;
pub use context::memory_admin;
pub use context::memory_compiler;
pub use evidence::data_trusts;
pub use evidence::evidence_packs;
pub use evidence::ledger;
pub use evidence::proof_summaries;
pub use evidence::selective_disclosure;
pub use features::causal_discovery;
pub use features::digital_twin;
pub use features::meeting_memory;
pub use features::pagination_follower;
pub use features::red_team;
pub use features::regulatory_packs;
pub use features::toll_free_router;
pub use integrations::cloud_ops;
pub use platform::hook_contract;
pub use platform::local_custody;
pub use platform::oauth_vault;
pub use platform::telemetry_privacy;
pub use session::staged_restore;
pub use session::startup_budget;
pub use team::customer_bundles;
pub use team::education_licensing;
pub use team::key_inheritance;
pub use team::partner_federation;

// Tranche: hidden receipt verbs (built + standalone-tested modules)
pub use sync::event_sync;

// Live-host smoke, org-brain answers, orphan reaping and permissions drill.

// Tranche: hidden receipt verbs (built + standalone-tested modules).

// Wave-6 gate cores (built + standalone-tested modules).

// Wave-6 receipt cores (built + standalone-tested modules).

// MC-26 — honest annotations and hints trust core.

// Wave-6 receipt cores (built + standalone-tested modules).
// F118/F123/F132/F138 — real-wired hidden receipt verbs.

// Wave-6 production-wired cores (built + standalone-tested modules).

// Wave-6 F86/F87/F88/F89 — hidden receipt cores (built + standalone-tested).

// Wave-6 F63/F65/F68/F69 — hidden receipt cores (built + standalone-tested).

// Wave-6 F98/F104/F105/F107/F108 — hidden receipt cores (built + standalone-tested).

// Wave-6 F82/F83/F84/F85 — hidden receipt cores (built + standalone-tested).

// Wave-6 HA-05/HA-12/HA-29 — hidden receipt cores (built + standalone-tested).

// Wave-6 F16/F71/F117/F152/F161 — hidden receipt cores (built + standalone-tested).
// Bounded, I/O-free kernels: decision seams, not the full production subsystems.

// Wave-6 P0-01..P0-04 — hidden receipt kernels (built + standalone-tested).
// CLI-side checkers over supplied evidence: not cloud enforcement, and not
// proof that any gate passed.

// Wave-6 P0-05..P0-08 — hidden receipt kernels (built + standalone-tested).
// CLI-side checkers over supplied evidence: not cloud enforcement, and not
// proof that any gate passed.

// Wave-6 P0-10..P0-12 and P0-16 — hidden receipt kernels (built + standalone-tested).
// CLI-side checkers over supplied evidence: not cloud enforcement, and not
// proof that any gate passed.

// Wave-6 F171 — bounded host-fixture gate over caller-supplied fixtures:
// an admissibility checker, NOT the full multi-host pilot proof.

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
    fn the_harness_is_only_probed_when_an_address_is_explicitly_set() {
        assert_eq!(explicit_harness_socket(None), None);
        assert_eq!(
            explicit_harness_socket(Some(std::ffi::OsString::new())),
            None,
            "an empty variable must not fall back to the per-PID socket"
        );
        assert_eq!(
            explicit_harness_socket(Some(std::ffi::OsString::from("/tmp/harness.sock"))),
            Some(std::path::PathBuf::from("/tmp/harness.sock"))
        );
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
