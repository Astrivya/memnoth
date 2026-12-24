# Command Execution Flow

Traces the full path of a command from shell invocation to process exit.

## Entry Sequence

```
$ mn vault status --json
        │
        ▼
┌─ src/main.rs ──────────────────────────────────────────────┐
│  1. Install panic hook                                      │
│  2. Resolve logging (MEMNOTH_LOG > RUST_LOG > MEMNOTH_DEBUG)│
│  3. Start startup trace                                     │
│  4. Spawn worker thread (16 MiB stack)                      │
│  5. Call memnoth::run()                                     │
│  6. Propagate ExitCode from thread                          │
└──────────────────────────────┬─────────────────────────────┘
                               │
                               ▼
┌─ src/lib.rs :: run() ──────────────────────────────────────┐
│  1. Parse argv → Cli struct (clap)                          │
│     • Extract global flags: --root, --vault, --namespace,  │
│       --json, --quiet, --trust-folder, --resume            │
│     • Extract Verb variant + its arguments                  │
│  2. validate_registry()                                     │
│     • Every clap verb → has CommandSpec row?                │
│     • Every CommandSpec row → clap parses it?               │
│     • Mismatch → exit 1 with diff                           │
│  3. needs_harness(verb)? → connect to harness API if needed  │
│  4. needs_trust(verb)? → verify workspace trust             │
│  5. env_load_allowed(verb)? → load .env                     │
│  6. Build AppContext (paths, config, trust, harness)        │
│  7. Call commands::execute(ctx, verb)                       │
│  8. Format and emit Outcome                                 │
│  9. Return ExitCode                                         │
└──────────────────────────────┬─────────────────────────────┘
                               │
                               ▼
┌─ src/commands.rs :: execute() ─────────────────────────────┐
│  match verb {                                               │
│    Verb::Vault(VaultArgs {                                 │
│      cmd: VaultCommand::Status { .. }                      │
│    }) => {                                                 │
│      let result = vault::status(&ctx, &args);              │
│      Outcome::ok(result)                                    │
│    }                                                       │
│    ... // 71 match arms                                     │
│  }                                                          │
└──────────────────────────────┬─────────────────────────────┘
                               │
                               ▼
┌─ src/vault/status.rs (example) ────────────────────────────┐
│  • Open vault SQLite database                               │
│  • Query belief counts, contradictions, sync state          │
│  • Return VaultStatus struct                                │
└──────────────────────────────┬─────────────────────────────┘
                               │
                               ▼
┌─ Back in lib.rs ───────────────────────────────────────────┐
│  1. Match Outcome variant                                   │
│  2. If --json: serialize to JSON, print to stdout           │
│  3. If --quiet: suppress human-readable output              │
│  4. Otherwise: format human-readable text, print            │
│  5. On error: print to stderr, return non-zero ExitCode     │
└────────────────────────────────────────────────────────────┘
        │
        ▼
$ echo $?
0
```

## Verb Routing Table

The dispatcher in `commands.rs` routes every verb to its implementation module:

| Verb | Module | Notes |
|------|--------|-------|
| `session` | `src/session/` | Start, resume, list, delete sessions |
| `ask` | `src/agent/ask.rs` | Single-turn agent query |
| `vault` | `src/vault/` | 28 subcommands (init, status, sync, backup, …) |
| `kg` | `src/kg/` | Code graph: index, search, impact, callers |
| `mcp` | `src/mcp/` | add, call, test, connect, refresh, token, serve |
| `auth` | `src/platform/` | login, logout, whoami, device flow |
| `config` | `src/platform/config_cmd.rs` | get, set, list, edit |
| `update` | `src/platform/update_cmd.rs` | Self-update check and apply |
| `completion` | `src/platform/completion.rs` | Generate shell completions |
| `doctor` | `src/platform/doctor.rs` | Environment diagnostics |
| `version` | inline | Print version from Cargo.toml |
| `skills` | `src/platform/` | List, install, manage agent skills |
| `delegate` | `src/agent/` | Scoped subagent execution |
| `agents` | `src/agent/` | Agent management (run not yet implemented, exits 8) |
| `sync` | `src/sync/` | status, now, restore with --project / --team |
| `team` | `src/team/` | Grants, org, team pack operations |
| … (71 total) | | |

## Global Flags

Flags defined on the `Cli` struct in `src/cli.rs` apply to every verb:

| Flag | Effect |
|------|--------|
| `--root <path>` | Override workspace root directory |
| `--vault <path>` | Override vault database path |
| `--namespace <name>` | Select vault namespace |
| `--json` | Emit JSON instead of human-readable text |
| `--quiet` | Suppress non-essential output |
| `--trust-folder` | Auto-trust the current folder (skip prompt) |
| `--resume` | Resume the most recent session |

## Exit Codes

| Code | Meaning |
|------|---------|
| 0 | Success |
| 1 | Generic error |
| 2 | Usage / argument error |
| 3 | Configuration error (missing provider, bad config) |
| 8 | Not implemented (e.g., `agents run`) |

Defined and tested in `CLI/tests/exit_codes.rs`.

## Registry Parity Gate

At startup, `validate_registry()` enforces that the clap-parsed verb set and the `CommandSpec` registry are identical:

```
clap verbs  ──must match──▶  CommandSpec rows
CommandSpec rows  ──must match──▶  clap verbs
```

If either direction has an extra entry, the process exits with a diff showing the mismatch. This gate runs on every invocation and is also tested in `tests/registry_parity.rs`.

Adding a verb to `src/cli.rs` without adding its `CommandSpec` row (or vice versa) fails immediately — not at CI time, but at runtime.

---

## Further Reading

- [ARCHITECTURE.md](ARCHITECTURE.md) — system-level component map
- [concepts/verb.md](concepts/verb.md) — deep dive into the Verb enum
- [concepts/session_lifecycle.md](concepts/session_lifecycle.md) — session state machine
