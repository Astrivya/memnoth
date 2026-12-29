# agent/ — Centralized Reference

Deep-dive companion to [src/agent/README.md](../../src/agent/README.md).

## Dependency Map

```mermaid
graph LR
    subgraph "Crate dependencies"
        MA["memnoth-agent"]
        MC["memnoth-context"]
        ME["memnoth-engine"]
        MH["memnoth-harness-api"]
        MS["memnoth-session"]
        MAuth["memnoth-auth"]
    end

    PROVIDER["provider.rs"] --> MA
    PROVIDER --> MC
    PROVIDER --> ME
    PROVIDER --> MH
    PROVIDER --> MS
    PROVIDER --> MAuth
    PROVIDER --> CLI["crate::cli::Verb"]
    PROVIDER --> CMD["crate::commands::execute"]

    style PROVIDER fill:#e91e63,color:#fff
```

## Tool Surface

The `Tools` trait exposes the same verbs a slash command runs:

| Tool family | Prefix | Examples |
|-------------|--------|---------|
| Vault | `vault_` | `vault_recall`, `vault_history`, `vault_asof`, `vault_contradictions` |
| Code graph | `kg_` | `kg_index`, `kg_search`, `kg_callers`, `kg_impact` |
| File | `read_file`, `write_file` | Path-checked, preview-before-write |
| Search | `search_text` | Workspace text search |
| Diagnostics | `get_diagnostics` | Post-edit LSP feedback |
| MCP | `mcp_*` | Dynamic, from agent's server list |

### Read-Only Subset (ask mode)

`READ_ONLY_TOOLS` const in `ask.rs`:

```
vault_recall, vault_history, vault_asof, vault_contradictions,
kg_index, kg_search, kg_callers, kg_callees, kg_def, kg_impact,
read_file, get_diagnostics, search_text
```

No `Approver` is constructed, so no writes are possible.

## Provider Resolution Chain

```
Config.provider
    → ProviderConfig { kind, name, base_url, model }
    → Kind::default_base_url() / default_model() / key_env()
    → Settings::load(config)
        → context_window() / prompt_budget() / ready() / key_hint()
    → Pricing { FREE / cost_micros(input, output) }
```

## Turn Limits

| Constant | Value | Purpose |
|----------|-------|---------|
| `DEFAULT_MAX_TOKENS` | 4096 | Per-response cap |
| `MAX_ROUNDS` | 24 | Primary tool-loop budget |
| `RECOVERY_EXTRA_ROUNDS` | 24 | Second budget after provider error |
| `TOOL_RESULT_CHARS` | 4000 | Tool output clip |
| `ATTACHMENT_MAX_BYTES` | 10 MB | File attachment limit |

## Delegation Flow

```
mn delegate <name> <task>
    │
    ├─ Toolbox::run_delegate_prepared()
    │   ├─ Child allowlist (run_turn_scoped)
    │   ├─ Provider-backed child loop
    │   ├─ SubagentEvent::{Started, Progress, Returned, Failed}
    │   └─ DelegateOutcome
    │
    ├─ isolation: worktree: creates a per-child worktree, captures its diff, and cleans up
    └─ Fails closed on writes needing approval (headless has no approver)
```

Shared by the in-session `delegate` tool and `mn delegate`.

## File Safety (edit.rs)

| Guarantee | Mechanism |
|-----------|-----------|
| Path containment | `resolve()` canonicalises parent; `..` and absolute refused; symlink-safe |
| Exact match | `preview_edit()` must find exactly one snippet match |
| Preview | `Preview` struct with `before`/`after` context (14 lines) |
| Size limits | `MAX_FILE_BYTES = 256 KiB`, `MAX_READ_LINES = 2000`, `MAX_READ_BYTES = 8 MiB` |
| Refused paths | `.memnoth/graph.db`, `.git/` |

## Test Counts

| File | Inline tests |
|------|-------------|
| `provider.rs` | ~140 |
| `provider_stream.rs` | ~40 |
| `edit.rs` | 24 |
| `agent_mcp.rs` | 15 |
| `ask.rs` | 10 |
| `automation.rs` | 11 |
| `goals.rs` | 10 |
| `agents.rs` | 3 |

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/agent/README.md](../../src/agent/README.md)
