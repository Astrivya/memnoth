# mcp/ — MCP Surface

Serve the graph over MCP, register with seven host clients, prove the wire. Handles token minting, add/call/test, device-flow connect, and companion processes.

## Files

```
mcp/
├── mod.rs        Verb implementations + report structs (7,938 lines)
├── clients.rs    Host config discovery/merge: seven clients, five shapes (5,337 lines)
├── apps.rs       MCP Apps setup wizard: SEP-1865 UI resource (587 lines)
├── render.rs     Plain-text renderers for MCP verbs (541 lines)
└── health.rs     Probe health: three-claim composition (304 lines)
```

## Supported Host Clients

| Client | Config File | Shape |
|--------|-------------|-------|
| Claude Code | `~/.claude.json` | JSON object |
| Cursor | `~/.cursor/mcp.json` | JSON object |
| Codex | `~/.codex/config.toml` | TOML |
| Zed | `settings.json` → `context_servers` | JSON array |
| OpenCode | `opencode.json` / `opencode.jsonc` | JSON object |
| VS Code | `mcp.json` / `.vscode/mcp.json` | JSON object |
| Gemini | `settings.json` | JSON object |

## Architecture

```mermaid
graph TD
    subgraph "Verb layer"
        SERVE["serve"] --> SERVER["memnoth-mcp<br/>stdio server process"]
        DOCTOR["doctor"] --> PROBE["probe_host_launches<br/>health.rs"]
        ADD["add"] --> CLIENTS["clients.rs<br/>config read/merge/write"]
        CALL["call"] --> TOOL["call_tool<br/>any advertised tool"]
        TOKEN["token"] --> MINT["token_with_context"]
        REFRESH["refresh"] --> REFRESH_FN["HostTokenRefresh"]
        CONNECT["connect"] --> PAIR["pair_device<br/>RFC 8628"]
    end

    subgraph "Host configs"
        CLAUDE["~/.claude.json"]
        CURSOR["~/.cursor/mcp.json"]
        CODEX["~/.codex/config.toml"]
        ZED["settings.json"]
        OPENCODE["opencode.json"]
        VSCODE["mcp.json"]
        GEMINI["settings.json"]
    end

    CLIENTS --> CLAUDE
    CLIENTS --> CURSOR
    CLIENTS --> CODEX
    CLIENTS --> ZED
    CLIENTS --> OPENCODE
    CLIENTS --> VSCODE
    CLIENTS --> GEMINI

    subgraph "Rendering"
        RENDER["render.rs"]
    end

    ADD --> RENDER
    CALL --> RENDER
    DOCTOR --> RENDER
    TOKEN --> RENDER

    style SERVER fill:#4caf50,color:#fff
    style CLIENTS fill:#ff9800,color:#fff
```

## Safety Rules

1. A config file that cannot be parsed is **never rewritten**.
2. Only the `memnoth` entry changes — all other servers are preserved.
3. Tokens are written only into the client's config, rendered only via `mask_token`.
4. `find_binary` returns `None` under `cfg!(test)` — host CLIs are unreachable from unit tests.

## Health Model

A probe makes three claims; health is their composition:

| Claim | Meaning |
|-------|---------|
| Process started | The host client spawned the server |
| Handshake answered | MCP initialize returned a valid response |
| `tools/list` returned tools | At least one tool was advertised |

`health.rs` isolates this as pure functions: `tools_list_outcome()`, `probe_is_stale()`, `launch_is_stale()`.

## Report-Struct Pattern

Every verb returns a `Serialize` report struct. Text rendering is separate so `--json` and prose cannot drift.

| Verb | Report Struct |
|------|---------------|
| `mcp doctor` | `DoctorReport` |
| `mcp add` | `AddReport` |
| `mcp call` | `TestReport` |
| `mcp remove` | `RemoveReport` |
| `mcp list` | `ListReport` |
| `mcp test` | `TestReport` |
| `mcp selftest` | `SelftestReport` |
| `mcp token` | `TokenReport` |
| `mcp refresh` | `McpRefreshReport` |
| `mcp logs` | `LogsReport` |

## MCP Apps

`apps.rs` implements SEP-1865 setup wizard UI:

- `setup_wizard_ui_tool()` — tool descriptor for `setup_wizard_ui`
- `setup_resource_descriptor()` — resource at `ui://memnoth/setup`
- Embedded read-only HTML page speaking JSON-RPC over `postMessage`
- Buttons send the exact CLI command for a human to run; the page never writes config or tokens

---

**See also:** [docs/src/mcp.md](../../docs/src/mcp.md) for the centralized deep-dive.
