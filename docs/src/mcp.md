# mcp/ — Centralized Reference

Deep-dive companion to [src/mcp/README.md](../../src/mcp/README.md).

## Host Client Matrix

| Client | Config path | Format | Deep link | Project scope |
|--------|-------------|--------|-----------|---------------|
| Claude Code | `~/.claude.json` | JSON | No | No |
| Cursor | `~/.cursor/mcp.json` | JSON | No | No |
| Codex | `~/.codex/config.toml` | TOML | No | No |
| Zed | `settings.json` → `context_servers` | JSON | Yes | No |
| OpenCode | `opencode.json(c)` | JSON | Yes | Yes |
| VS Code | `mcp.json` / `.vscode/mcp.json` | JSON | No | No |
| Gemini | `settings.json` | JSON | No | No |

## Registration Strategies

| Strategy | Used by | Mechanism |
|----------|---------|-----------|
| `host_cli` | Claude Code | `claude mcp add` (preferred) |
| `config_write` | Cursor, Zed, VS Code, Gemini | Direct config file edit |
| `config_toml` | Codex | TOML parse + merge |
| `opencode_json` | OpenCode | JSON with project scoping |

## Safety Rules

1. Unparseable file → never rewritten
2. Only the `memnoth` entry changes
3. Tokens written only into client config, rendered via `mask_token`
4. `find_binary` returns `None` under `cfg!(test)`

## Health Model

```rust
// health.rs — three claims, health is their composition
tools_list_outcome(replies)  → ToolsListOutcome
probe_is_stale(snapshot)     → bool
launch_is_stale(launch)      → bool
```

| Claim | Checked by |
|-------|-----------|
| Process started | Host launch probe |
| Handshake answered | MCP initialize response |
| `tools/list` returned tools | Tool count > 0 |

## MCP Apps (SEP-1865)

| Item | Value |
|------|-------|
| Tool name | `setup_wizard_ui` |
| Resource URI | `ui://memnoth/setup` |
| MIME type | `text/html` |
| Protocol version | `2026-01-26` |
| Max message | 64 KiB |
| Mechanism | JSON-RPC over `postMessage` |

The embedded HTML page never writes config or tokens. Buttons send the exact CLI command for a human to run.

## Verb → Report Struct Mapping

| Verb | Report struct | Key fields |
|------|---------------|------------|
| `mcp serve` | (stdio, no report) | — |
| `mcp doctor` | `DoctorReport` | `HostLaunch[]`, `healthy()`, `is_probe_stale()` |
| `mcp add` | `AddReport` | `ClientVerification`, `AppliedMcpAction` |
| `mcp call` | `TestReport` | tool result, timing |
| `mcp remove` | `RemoveReport` | per-client result |
| `mcp list` | `ListReport` | `ClientStatus[]` |
| `mcp test` | `TestReport` | handshake, tools, latency |
| `mcp selftest` | `SelftestReport` | server-side checks |
| `mcp token` | `TokenReport` | token, expiry, claims |
| `mcp refresh` | `McpRefreshReport` | `HostTokenRefresh[]` |
| `mcp logs` | `LogsReport` | `SessionLogEntry[]` |
| `mcp profile show/set` | `ProfileShowReport` / `ProfileSetReport` | profile name |
| `mcp exposes` | `ExposesReport` | `ProfileExposure[]` |

## Constants

| Constant | Value |
|----------|-------|
| `CALL_TIMEOUT` | 30 s |
| `COMPANION_LOG_LIMIT_BYTES` | bounded |
| `SERVER_NAME` | `"memnoth"` |

## Test Counts

139 test attributes across 5 files.

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/mcp/README.md](../../src/mcp/README.md)
