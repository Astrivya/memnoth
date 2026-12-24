# context/ — Centralized Reference

Deep-dive companion to [src/context/README.md](../../src/context/README.md).

## AppContext Resolution

```mermaid
graph TD
    CLI["Cli struct"] --> RESOLVE["AppContext::resolve(cli)"]
    RESOLVE --> ROOT["root<br/>--root or cwd"]
    RESOLVE --> VAULT["vault_path<br/>--vault or ~/.memnoth/vault.db"]
    RESOLVE --> GRAPH["graph_path<br/>{root}/.memnoth/graph.db"]
    RESOLVE --> SESSIONS["sessions_dir<br/>~/.memnoth/sessions/"]
    RESOLVE --> CONFIG["config_path<br/>~/.memnoth/config.toml"]
    RESOLVE --> MCPBIN["mcp_binary<br/>env → beside → PATH"]
    RESOLVE --> HOME["home<br/>MEMNOTH_HOME or $HOME/.memnoth"]

    style RESOLVE fill:#2196f3,color:#fff
```

## Config Sections

| Section | Type | Fields |
|---------|------|--------|
| `provider` | `ProviderConfig` | kind, name, base_url, model |
| `sync` | `SyncConfig` | enabled |
| `privacy` | `PrivacyConfig` | mode, telemetry_enabled |
| `ui` | `UiConfig` | theme, screen_reader, thinking, mode, autonomy, … |
| `onboarding` | `OnboardingRecord` | version, completed, skipped |
| `tools` | `ToolsConfig` | denied (list) |
| `update` | `UpdatePolicy` | channel, pin_version, auto_apply |

**Never holds a secret.** A token is never stored in Config.

## Session Mode Resolution

```
org_policy (Require / RequireStrict / Forbid)
    → env_value (MEMNOTH_INCOGNITO)
    → explicit_flag (--incognito)
    → SessionMode::{Normal, Incognito, IncognitoStrict}
```

Invalid `MEMNOTH_INCOGNITO` → fail closed (error, never guess).

## Compile Core (context_compile.rs)

```
TaskIr (exact facts reserved against budget)
    ↓
compile(estimator) → CompilePlan
    ↓
check_exact_preservation(task, plan) → Result<(), Vec<String>>
    ↓
Overflow refused with the overflow named
```

Estimator is a parameter. `ESTIMATOR_ID = "mn-ratio-chars4/1"`.

## Verify Core (context_verify.rs)

Re-derives prefix identity from recorded layer pieces with the same function the assembler used (`memnoth_context::prefix_hash`). Mismatch is a failure, never a warning.

Deliberately pure: no files, no network, no model.

## Compaction Loss

Per compaction event:

| Partition | Meaning |
|-----------|---------|
| `kept_verbatim` | Unchanged |
| `tail_kept` | Recent portion preserved |
| `summarised` | Replaced by summary |
| `dropped` | Removed with reason |

Records ride on `crate::provider::Answer` (in-turn) or `/compact` outcome. Persisted as `CompactionLossRow` (session format v7).

## MCP Binary Resolution

| Source | Priority | Trigger |
|--------|----------|---------|
| `Env` | 1 | `MEMNOTH_MCP_BIN` set |
| `Beside` | 2 | Binary next to executable |
| `Path` | 3 | Found on PATH |

`McpServer::matches_this_build()` checks version consistency.

## Test Counts

~20 tests in `mod.rs`, plus external coverage in `tests/context/` (6 files).

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/context/README.md](../../src/context/README.md)
