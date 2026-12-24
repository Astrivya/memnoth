# Architecture

System-level design of the memnoth CLI. Covers component boundaries, data flow, and the relationships between the binary, the workspace crates, and the external services it talks to.

## High-Level Component Map

```
┌─────────────────────────────────────────────────────────────────────┐
│                         User Terminal                               │
│                     mn <verb> [args]                                │
└──────────────────────────────┬──────────────────────────────────────┘
                               │ argv
                               ▼
┌─────────────────────────────────────────────────────────────────────┐
│  src/main.rs — Process Entry                                        │
│  • Startup trace    • Logging (MEMNOTH_LOG / RUST_LOG)              │
│  • Panic hook       • Worker thread (16 MiB stack)                  │
└──────────────────────────────┬──────────────────────────────────────┘
                               │ memnoth::run()
                               ▼
┌─────────────────────────────────────────────────────────────────────┐
│  src/lib.rs — Orchestration                                         │
│  • Parse CLI (clap)                                                  │
│  • validate_registry() — parity gate                                │
│  • Workspace trust check                                            │
│  • Load .env                                                         │
│  • Build AppContext                                                  │
│  • Dispatch → commands::execute()                                   │
└──────────────────────────────┬──────────────────────────────────────┘
                               │ Verb enum
                               ▼
┌─────────────────────────────────────────────────────────────────────┐
│  src/commands.rs — Dispatcher                                       │
│  match verb {                                                        │
│    Verb::Session(...) → session::...                                │
│    Verb::Vault(...)   → vault::...                                  │
│    Verb::Mcp(...)     → mcp::...                                    │
│    Verb::Kg(...)      → kg::...                                     │
│    ... 71 variants                                                   │
│  }                                                                   │
└──────┬────────┬────────┬────────┬────────┬────────┬────────────────┘
       │        │        │        │        │        │
       ▼        ▼        ▼        ▼        ▼        ▼
┌─────────┐ ┌──────┐ ┌──────┐ ┌──────┐ ┌──────┐ ┌──────────┐
│ session/ │ │vault/│ │ mcp/ │ │ kg/  │ │ tui/ │ │ platform/│
│ ...      │ │ ...  │ │ ...  │ │ ...  │ │ ...  │ │ ...      │
└─────────┘ └──────┘ └──────┘ └──────┘ └──────┘ └──────────┘
       │        │        │        │        │        │
       ▼        ▼        ▼        ▼        ▼        ▼
┌─────────────────────────────────────────────────────────────────────┐
│  crates/ — 31 workspace crates                                      │
│  memnoth-command    memnoth-mcp       memnoth-auth                   │
│  memnoth-codegraph  memnoth-context   memnoth-session                │
│  memnoth-sandbox    memnoth-engine    memnoth-cloud-client           │
│  ...                                                                 │
└──────────────────────────────┬──────────────────────────────────────┘
                               │
                               ▼
┌─────────────────────────────────────────────────────────────────────┐
│  External                                                            │
│  • Local filesystem (vault SQLite, code graph, config)               │
│  • Control plane API (memnoth-cloud, HTTPS)                         │
│  • Host MCP servers (stdio / HTTP)                                  │
│  • OS keyring (auth tokens)                                         │
└─────────────────────────────────────────────────────────────────────┘
```

## Binary Targets

`Cargo.toml` declares two binaries that share a single entry point:

| Binary | Path | Notes |
|--------|------|-------|
| `memnoth` | `src/main.rs` | Primary binary |
| `mn` | `src/bin/mn.rs` | Alias — `include!("../main.rs")`, no drift possible |

Both binaries are identical at compile time. `src/bin/mn.rs` is a single `include!` directive.

## Dependency Direction

Dependencies flow **one way**: the public CLI depends on published crates; the crates never depend on the CLI.

```
memnoth-cloud  ──depends on──▶  CLI published crates
CLI            ──must not──▶   memnoth-cloud
```

The `memnoth-cloud-client` crate lives inside `CLI/crates/` on purpose — it is the public contract for what leaves the user's machine. The server-side implementation (tenant model, entitlements, billing, SCIM) stays in the private `memnoth-cloud/` repository.

## Key Abstractions

### AppContext

Constructed in `lib.rs` after parsing and validation. Holds resolved paths, loaded config, trust state, and optional harness connection. Passed to every verb handler via `commands::execute(ctx, verb)`.

### CommandSpec / CommandRegistry

Defined in `crates/memnoth-command/`. Every verb has exactly one `CommandSpec` row. This single source of truth drives:

- CLI help output
- TUI palette and slash commands
- MCP tool listings
- Shell completions
- Man pages
- `contract/commands.json`

Parity is enforced by `tests/registry_parity.rs`: every clap-parsed verb must have a registry row, and vice versa.

### Verb

71 variants defined in `src/cli.rs`. Split into two display groups by `display_order`:

- `display_order < 1000` → **Commands** (primary surface: `session`, `ask`, `vault`, `kg`, `mcp`, `auth`, `config`, `update`, `completion`, `doctor`, `version`, `skills`)
- `display_order >= 1000` → **Features** (extended surface, hidden from default `--help`)

`mn help --all` prints every variant.

### Outcome

Returned by every verb handler. Carries human-readable text and optional JSON payload. `output::emit()` in `src/platform/output.rs` formats and prints based on `--json` / `--quiet` flags.

## Crate Dependency Graph (simplified)

```mermaid
graph TD
    MAIN[src/main.rs] --> LIB[src/lib.rs]
    LIB --> COMMANDS[src/commands.rs]
    COMMANDS --> AGENT[src/agent]
    COMMANDS --> VAULT[src/vault]
    COMMANDS --> MCP[src/mcp]
    COMMANDS --> KG[src/kg]
    COMMANDS --> TUI[src/tui]
    COMMANDS --> PLATFORM[src/platform]
    COMMANDS --> SESSION[src/session]
    COMMANDS --> SYNC[src/sync]
    COMMANDS --> TEAM[src/team]
    COMMANDS --> CONTEXT[src/context]
    COMMANDS --> EVIDENCE[src/evidence]
    COMMANDS --> FEATURES[src/features]
    COMMANDS --> INTEGRATIONS[src/integrations]

    AGENT --> C_AGENT[crates/memnoth-agent]
    MCP --> C_MCP[crates/memnoth-mcp]
    MCP --> C_MCP_AUTH[crates/memnoth-mcp-auth]
    KG --> C_CODEGRAPH[crates/memnoth-codegraph]
    COMMANDS --> C_COMMAND[crates/memnoth-command]
    PLATFORM --> C_SANDBOX[crates/memnoth-sandbox]
    PLATFORM --> C_AUTH[crates/memnoth-auth]
    INTEGRATIONS --> C_CLOUD[crates/memnoth-cloud-client]
    SESSION --> C_SESSION[crates/memnoth-session]
    CONTEXT --> C_CONTEXT[crates/memnoth-context]

    style MAIN fill:#f44336,color:#fff
    style LIB fill:#e91e63,color:#fff
    style COMMANDS fill:#9c27b0,color:#fff
    style C_COMMAND fill:#4caf50,color:#fff
    style C_CLOUD fill:#ff9800,color:#fff
```

## Error Handling

Errors bubble up through `Result<T, ErrorOutcome>` from verb handlers to `commands::execute()`. `ErrorOutcome` carries:

- A user-facing message
- An exit code (0 = success, 1 = generic, 2 = usage, 3 = config, 8 = not implemented)
- Optional JSON error body (when `--json` is set)

Exit codes are documented in `CLI/tests/exit_codes.rs`.

## Platform Considerations

- **Windows**: worker thread with 16 MiB stack avoids stack overflow in deep clap trees. `build.rs` kills stale debug processes before linking.
- **macOS / Linux**: standard process model, no special entry-point handling.
- **Toolchain**: pinned to `1.98.0` via `rust-toolchain.toml`. Local and CI builds share one channel.

## Testing Architecture

| Layer | Location | Count | Notes |
|-------|----------|-------|-------|
| Unit | inline `#[test]` in `src/` | ~3,000 | In-module |
| Integration | `tests/` | 150+ files | Each file is its own crate |
| Registry parity | `tests/registry_parity.rs` | 1 | clap ↔ CommandSpec gate |
| Version surfaces | `tests/version_surfaces.rs` | 1 | Cargo.toml ↔ package consistency |
| Fuzz | `fuzz/` | targets | LibFuzzer, vault SQLite + belief events |
| Host CLI hermetic | `tests/mcp_add.rs` | 1 | Fake shim on private PATH |

---

## Further Reading

- [FLOW.md](FLOW.md) — step-by-step command execution path
- [src/README.md](src/README.md) — folder-by-folder source breakdown
- [concepts/README.md](concepts/README.md) — deep dives into core abstractions
- [crates/README.md](crates/README.md) — workspace crate reference
