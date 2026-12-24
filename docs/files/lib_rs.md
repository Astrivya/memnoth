# src/lib.rs — Orchestration

Crate root. `run()` is the sole entry point: parse → validate → trust → context → dispatch. Also the public re-export surface and the registry parity gate.

**Location:** `src/lib.rs` · **Lines:** 660

## run() Flow

```rust
pub fn run() -> ExitCode
```

```
1.  net_guard::strip_proxy_env()
    Strip proxy env vars before any network touch.

2.  Build cli::root_command() → get_matches() → Cli::from_arg_matches()
    Clap answers --version/--help/bad args inside the parser.

3.  validate_registry(&cmd, &cli)
    If mismatch → print diff to stderr → exit 1.

4.  Harness API handshake (only if needs_harness(verb))
    Spawn tokio runtime, connect Stream, send Hello, read HelloOk.
    Refused connection tolerated (.ok()).
    Skipped for: Version, Help, Completion, Schema, Watchdog, HarnessCompatMatrix.

5.  Workspace trust (only if needs_trust(verb))
    trust::check(&root, cli.trust_folder)
    Trust-required: bare session, Session, Onboarding, Ask, Kg, Mcp, Open,
                    Serve, Watch, Batch, Parallel, Worktree, Agents,
                    Automation, Setup, Btw, Compact, Recap, Delegate, Incognito
    Trust-free: doctor, trust, auth, version, completion, update, config

6.  env_file::load() (only after trust passes)

7.  AppContext::new(&cli)

8.  If interactive and verb is None or Session → tui::run(&ctx, &session_name)
    If Verb::Onboarding → tui::run_tour

9.  If verb: commands::execute(&ctx, &verb) → output::emit(json, &outcome)
    Then: passive update notice (once/day) on stderr
    Then: report::flush(3s) after kg index

10. No verb (pipe/json) → run_session() synthesizes Verb::Session(Start)

11. fail(json, &ErrorOutcome) → output::emit_error or emit_error_envelope
```

## validate_registry()

```rust
fn validate_registry(cmd: &clap::Command, _cli: &Cli) -> ExitCode
```

Collects clap subcommand names into a `HashSet`, builds `memnoth_command::build_p0_registry().build()`, collects each spec's `cli_path.first()`.

- Extra in clap, missing in registry → `registry mismatch: these verbs parse but have no CommandSpec row: ...`
- Extra in registry, missing in clap → `...these registry rows name no verb in src/cli.rs: ...`
- Either direction mismatch → exit 1

## Public Re-exports

```rust
// Modules
pub use agent;      pub use bench;     pub use code;
pub use context;    pub use evidence;  pub use features;
pub use integrations; pub use kg;      pub use mcp;
pub use platform;   pub use session;   pub use setup;
pub use sync;       pub use team;      pub use tui;
pub use vault;

// Key types
pub use context::{AppContext, Config, DEFAULT_MCP_URL, DEFAULT_PROFILE};

// Verb-level re-exports (crate-root paths)
pub use agent::{agent_mcp, agents, ask, automation, provider, provider_stream, ...};
pub use output;     pub use doctor;    pub use telemetry;
pub use trust;      pub use update_cmd; pub use completion;
pub use sandbox;    pub use watch;     pub use watchdog;
pub use worktree;   pub use receipt;   pub use audit_cmd;
// ... dozens more
```

This is why files reference siblings as `crate::bench_trs::run(...)` instead of `crate::bench::bench_trs::run(...)`.

## Diagram

```mermaid
graph TD
    MAIN["main.rs"] --> RUN["lib.rs :: run()"]
    RUN --> PARSE["Parse CLI (clap)"]
    PARSE --> REGISTRY["validate_registry()"]
    REGISTRY -->|mismatch| EXIT1["exit 1 + diff"]
    REGISTRY -->|ok| HARNESS["Harness handshake<br/>(if needed)"]
    HARNESS --> TRUST["trust::check()<br/>(if needed)"]
    TRUST -->|fail| EXIT2["exit + error"]
    TRUST -->|pass| ENV["env_file::load()"]
    ENV --> CTX["AppContext::new()"]
    CTX --> INTERACTIVE{"interactive?"}
    INTERACTIVE -->|yes, no verb| TUI["tui::run()"]
    INTERACTIVE -->|yes, Session| TUI
    INTERACTIVE -->|verb present| DISPATCH["commands::execute()"]
    DISPATCH --> EMIT["output::emit()"]
    EMIT --> EXITCODE["ExitCode"]

    style RUN fill:#e91e63,color:#fff
    style REGISTRY fill:#f44336,color:#fff
```

## Tests

4 tests in `mod startup_tests`, all on a 32 MiB stack thread:

| Test | Asserts |
|------|---------|
| `version_flag_is_answered_by_the_parser_before_any_startup_work` | `--version` exits before any runtime cost |
| `one_clap_tree_answers_both_parse_and_registry_validation` | Same tree serves both purposes |
| `turn_running_verbs_need_trust_so_their_dotenv_is_gated` | Trust-gated verbs load .env only after trust |
| `pure_output_verbs_skip_the_harness_handshake` | Version/Help/etc. never connect |

---

**See also:** [docs/files/lib_rs.md](../../docs/files/lib_rs.md) · [docs/ARCHITECTURE.md](../ARCHITECTURE.md)
