# agent/ — Model-Facing Agent Runtime

The turn loop: one conversation against a provider, with the vault and code graph as tools. Owns provider resolution, transport (Anthropic + OpenAI-compatible), tool dispatch, and the headless entry points.

## Files

```
agent/
├── mod.rs              Module declarations (10 pub mod, no re-exports)
│
├── provider.rs         Provider resolution, transport, tool loop (~10,700 lines)
├── provider_stream.rs  SSE framing + per-wire-shape reducers (~80 KB)
├── ask.rs              mn ask — headless single-turn (17 KB)
├── edit.rs             File read/edit with path safety (46 KB)
├── agent_mcp.rs        Agent's outbound MCP server list (31 KB)
├── automation.rs       Hooks, actions, CI integration (36 KB)
├── agents.rs           mn agents list|run|result|unpack (13 KB)
├── goals.rs            Durable per-session goals and plans (9.8 KB)
├── mission_board.rs    Three-lane fleet partition (5.2 KB)
└── model_profiles.rs   Exact model→profile resolution (6.9 KB)
```

## Architecture

```mermaid
graph TD
    subgraph "Entry points"
        ASK["ask.rs<br/>mn ask"]
        AGENTS["agents.rs<br/>mn agents"]
        TUI["TUI session loop"]
    end

    subgraph "Engine"
        PROVIDER["provider.rs<br/>resolution + transport + tool loop"]
        STREAM["provider_stream.rs<br/>SSE framing"]
    end

    subgraph "Tool surface"
        EDIT["edit.rs<br/>file read/write"]
        AGENTMCP["agent_mcp.rs<br/>outbound MCP"]
        TOOLS["Tools trait<br/>vault, kg, read_file, search"]
    end

    subgraph "State"
        GOALS["goals.rs<br/>GoalStore"]
        BOARD["mission_board.rs<br/>WorkItem partition"]
        PROFILES["model_profiles.rs<br/>exact match"]
    end

    subgraph "Traits"
        TRAIT_TOOLS["trait Tools"]
        TRAIT_APPROVER["trait Approver"]
        TRAIT_QUESTIONER["trait Questioner"]
    end

    ASK --> PROVIDER
    AGENTS --> PROVIDER
    TUI --> PROVIDER
    PROVIDER --> STREAM
    PROVIDER --> TRAIT_TOOLS
    PROVIDER --> TRAIT_APPROVER
    PROVIDER --> TRAIT_QUESTIONER
    TRAIT_TOOLS --> EDIT
    TRAIT_TOOLS --> AGENTMCP

    style PROVIDER fill:#e91e63,color:#fff
    style TRAIT_TOOLS fill:#4caf50,color:#fff
```

## Provider Resolution

`provider.rs` resolves provider → model → endpoint → key:

| Enum | Variants |
|------|----------|
| `Kind` | `Anthropic`, `OpenAi`, `Memnoth`, `Kilo` |
| `AuthStyle` | `parse()`, `header_name()`, `value_prefix()` |

`Settings::load(config)` reads from `Config`, resolves context window, prompt budget, pricing, and readiness.

## The Tool Loop

```
run_turn(ctx, exchanges, tools, limits)
    │
    ├─ assemble_system_prompt(root) → memnoth_context::assemble::Assembly
    ├─ send to provider (Anthropic /v1/messages or OpenAI /chat/completions)
    ├─ parse response text
    ├─ if tool call requested:
    │   ├─ verb_for(name, input) → crate::cli::Verb
    │   ├─ commands::execute(ctx, verb) → Outcome
    │   └─ append tool result (clipped to TOOL_RESULT_CHARS = 4000)
    ├─ repeat up to MAX_ROUNDS = 24
    └─ return Answer { text, tokens, rounds, layer_tokens, ... }
```

`TurnLimits` enforces max rounds, deadline, max tokens, max USD. `RECOVERY_EXTRA_ROUNDS = 24` allows a second budget after a provider error.

## Safety Guarantees

| Guarantee | Enforcement |
|-----------|-------------|
| Path cannot escape root | `edit.rs::resolve()` canonicalises parent, refuses `..`/absolute, symlink-safe |
| Edits require exact-once snippet match | `preview_edit()` must find exactly one match |
| Human-readable preview before write | `Preview` struct with `before`/`after` context |
| Read-only in `ask` mode | `READ_ONLY_TOOLS` const: vault_recall, kg_*, read_file, search_text |
| No approver → no writes | `ask.rs` constructs no `Approver` |

Refuses: `.memnoth/graph.db`, `.git/`, files over `MAX_FILE_BYTES = 256 KiB`.

## Traits

| Trait | Purpose |
|-------|---------|
| `Tools` | `call(name, input)`, `take_writes()`, `take_approvals()`, `bind_settings()` |
| `Approver` | Approve/deny write operations |
| `Questioner` | Ask the user mid-turn (`Question`, `QuestionOption`) |

These decouple the turn loop from the TUI — headless modes provide no-op or absent implementations.

## Delegation

`SubagentKind::{Started, Progress, Returned, Failed}` events flow through `SubagentEvent`. `DelegateOutcome` carries the child's final result. `Toolbox::run_delegate_prepared()` is shared by the in-session `delegate` tool and `mn delegate`.

---

**See also:** [docs/src/agent.md](../../docs/src/agent.md) for the centralized deep-dive.
