# MCP Client

Token minting, host registration, tool calls, device flow, and the health model.

## Architecture

```mermaid
graph TD
    subgraph "CLI verbs"
        SERVE["mcp serve<br/>stdio server"]
        DOCTOR["mcp doctor<br/>health probe"]
        ADD["mcp add<br/>host registration"]
        CALL["mcp call<br/>tool invocation"]
        TOKEN["mcp token<br/>JWT minting"]
        REFRESH["mcp refresh<br/>bearer rewrite"]
        CONNECT["mcp connect<br/>device flow"]
    end

    subgraph "Host configs"
        CLIENTS["clients.rs<br/>7 clients, 5 shapes"]
    end

    subgraph "Server"
        MCPBIN["memnoth-mcp<br/>stdio process"]
    end

    subgraph "Cloud"
        CONTROL["Control plane<br/>POST /api/v1/mcp/token"]
    end

    ADD --> CLIENTS
    SERVE --> MCPBIN
    TOKEN --> CONTROL
    CONNECT --> CONTROL
    DOCTOR --> CLIENTS

    style MCPBIN fill:#4caf50,color:#fff
    style CONTROL fill:#ff9800,color:#fff
```

## Host Registration Flow

```mermaid
graph LR
    ADD["mcp add"] --> DETECT{"Host CLI exists?"}
    DETECT -->|yes| CLI["claude mcp add<br/>(preferred)"]
    DETECT -->|no| FILE["Direct config write"]
    CLI --> VERIFY["Verify: server/discover"]
    FILE --> VERIFY
    VERIFY -->|ok| DONE["registered"]
    VERIFY -->|fail| NEEDS["needs restart"]

    style DONE fill:#4caf50,color:#fff
    style NEEDS fill:#ff9800,color:#fff
```

## Seven Clients, Five Shapes

| Client | Path | Format |
|--------|------|--------|
| Claude Code | `~/.claude.json` | JSON |
| Cursor | `~/.cursor/mcp.json` | JSON |
| Codex | `~/.codex/config.toml` | TOML |
| Zed | `settings.json` → `context_servers` | JSON array |
| OpenCode | `opencode.json(c)` | JSON |
| VS Code | `mcp.json` / `.vscode/mcp.json` | JSON |
| Gemini | `settings.json` | JSON |

### Safety Rules

1. Unparseable file → never rewritten
2. Only the `memnoth` entry changes
3. Tokens written only into client config
4. `mask_token()` for all rendering

## Health Model

Three claims; health is their composition:

| Claim | Checked by |
|-------|-----------|
| Process started | Host launch probe |
| Handshake answered | MCP initialize response |
| `tools/list` returned tools | Tool count > 0 |

```rust
// health.rs — pure functions
tools_list_outcome(replies) → ToolsListOutcome
probe_is_stale(snapshot)    → bool
launch_is_stale(launch)     → bool
```

## Token Minting

```
mn mcp token --project <id> --team <id>
    │
    ├─ Claims: org_id, project_id?, team_id?
    ├─ TTL: 1 hour
    ├─ Cost: 200 micros ($0.0002) per call
    └─ Zero balance → 402 E_BUDGET_EXHAUSTED
```

Local/stdio MCP never debits. Hosted MCP debits in the ingest transaction with ref `mcp:<event_id>`.

## Device Flow (RFC 8628)

```mermaid
sequenceDiagram
    participant CLI as mn mcp connect
    participant CP as Control Plane
    participant Browser as User Browser

    CLI->>CP: POST /device/code
    CP-->>CLI: device_code, user_code, verify_url
    CLI->>Browser: Open verify_url
    Browser->>CP: User enters user_code
    CLI->>CP: POST /token (poll)
    CP-->>CLI: access_token (when approved)
    CLI->>CLI: Store in keyring
```

## MCP Apps (SEP-1865)

| Item | Value |
|------|-------|
| Tool | `setup_wizard_ui` |
| Resource | `ui://memnoth/setup` |
| Mechanism | JSON-RPC over `postMessage` |
| Page behavior | Read-only; buttons send CLI commands for human to run |

## Constants

| Constant | Value |
|----------|-------|
| `CALL_TIMEOUT` | 30 s |
| `SERVER_NAME` | `"memnoth"` |
| `MEMNOTH_MCP_READ_ONLY` | `1` → local read-only add-on |

## Related

- [../src/mcp.md](../src/mcp.md) — centralized MCP reference
- [../src/mcp/README.md](../../src/mcp/README.md) — inline docs
