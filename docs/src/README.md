# src/ — Source Tree

The core source tree. Every folder here maps to a domain concern; every file inside has a single responsibility.

## Folder Map

```
src/
├── cli.rs            Verb enum (71 variants), Cli struct, help template
├── lib.rs            run() orchestration, validate_registry(), public re-exports
├── commands.rs       execute() dispatcher — matches Verb → module
├── main.rs           Process entry: worker thread, logging, panic hook
├── setup.rs          First-run initialization helpers
│
├── agent/            Agent orchestration: providers, goals, mission board, ask
├── bench/            Benchmark harness (display, handoff, kg, proof, repoqa, …)
├── bin/              mn.rs — include!("../main.rs") for the mn alias
├── code/             Code-graph sync, incremental index, symbol queries
├── context/          AppContext, config, checkpoint, compile/verify, local wiki
├── evidence/         Audit chain, receipts, ledger, selective disclosure
├── features/         Feature modules: counterfactual, glossary, red_team, …
├── integrations/     External services: cloud, billing, budget, watch, report
├── kg/               Knowledge-graph / code-graph operations (index, search, …)
├── mcp/              MCP client: add, call, test, connect, token, serve
├── platform/         OS-level: doctor, config, keys, sandbox, trust, update
├── session/          Session lifecycle: start, resume, list, delete, persist
├── setup/            Bootstrap: vault init, graph index, auth setup
├── sync/             Encrypted sync engine, conflicts, crypto, event sync
├── team/             Team/org: grants, team pack, key inheritance, licensing
├── tui/              Terminal UI: overlays, panes, command rows, theme
└── vault/            Temporal vault: 28 subcommands (init, backup, asof, …)
```

## Per-Folder Documentation

| Folder | Inline Doc | Centralized Doc |
|--------|-----------|-----------------|
| `agent/` | [src/agent/README.md](../src/agent/README.md) | [agent.md](agent.md) |
| `bench/` | [src/bench/README.md](../src/bench/README.md) | [bench.md](bench.md) |
| `bin/` | — (single file) | [bin.md](bin.md) |
| `code/` | [src/code/README.md](../src/code/README.md) | [code.md](code.md) |
| `context/` | [src/context/README.md](../src/context/README.md) | [context.md](context.md) |
| `evidence/` | [src/evidence/README.md](../src/evidence/README.md) | [evidence.md](evidence.md) |
| `features/` | [src/features/README.md](../src/features/README.md) | [features.md](features.md) |
| `integrations/` | [src/integrations/README.md](../src/integrations/README.md) | [integrations.md](integrations.md) |
| `kg/` | [src/kg/README.md](../src/kg/README.md) | [kg.md](kg.md) |
| `mcp/` | [src/mcp/README.md](../src/mcp/README.md) | [mcp.md](mcp.md) |
| `platform/` | [src/platform/README.md](../src/platform/README.md) | [platform.md](platform.md) |
| `session/` | [src/session/README.md](../src/session/README.md) | [session.md](session.md) |
| `setup/` | [src/setup/README.md](../src/setup/README.md) | [setup.md](setup.md) |
| `sync/` | [src/sync/README.md](../src/sync/README.md) | [sync.md](sync.md) |
| `team/` | [src/team/README.md](../src/team/README.md) | [team.md](team.md) |
| `tui/` | [src/tui/README.md](../src/tui/README.md) | [tui.md](tui.md) |
| `vault/` | [src/vault/README.md](../src/vault/README.md) | [vault.md](vault.md) |

## Data Flow Between Folders

```mermaid
graph LR
    subgraph "Entry"
        CLI[cli.rs] --> LIB[lib.rs] --> CMD[commands.rs]
    end

    subgraph "Domain modules"
        CMD --> AGENT[agent/]
        CMD --> VAULT[vault/]
        CMD --> MCP[mcp/]
        CMD --> KG[kg/]
        CMD --> TUI[tui/]
        CMD --> SESSION[session/]
        CMD --> SYNC[sync/]
        CMD --> TEAM[team/]
        CMD --> CONTEXT[context/]
        CMD --> EVIDENCE[evidence/]
        CMD --> PLATFORM[platform/]
        CMD --> FEATURES[features/]
        CMD --> INTEGRATIONS[integrations/]
    end

    subgraph "Shared infrastructure"
        CONTEXT --> CONFIG[Config / AppContext]
        PLATFORM --> OUTPUT[output::emit]
        EVIDENCE --> LEDGER[Receipt / Ledger]
    end

    VAULT --> EVIDENCE
    SESSION --> CONTEXT
    SYNC --> VAULT
    TEAM --> SYNC
    MCP --> INTEGRATIONS

    style CLI fill:#f44336,color:#fff
    style LIB fill:#e91e63,color:#fff
    style CMD fill:#9c27b0,color:#fff
```

## Module Visibility

All domain modules are `pub` re-exported from `lib.rs`:

```rust
pub use agent;
pub use code;
pub use context;
pub use evidence;
pub use features;
pub use integrations;
pub use kg;
pub use mcp;
pub use platform;
pub use session;
pub use sync;
pub use team;
pub use tui;
pub use vault;
```

This means external crates (and the `memnoth-cloud-client`) can call any public function in any module without going through `commands.rs`. The dispatcher is a convenience layer, not a gate.

---

**Next:** Pick a folder above, or read [ARCHITECTURE.md](../ARCHITECTURE.md) for the system-level view.
