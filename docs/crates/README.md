# Crates

Workspace crate reference. `Cargo.toml` lists 31 explicit workspace members plus the root package.

## Crate Dependency Direction

```
CLI (root package)
  ├── depends on ──▶ crates/memnoth-command
  ├── depends on ──▶ crates/memnoth-codegraph
  ├── depends on ──▶ crates/memnoth-mcp
  ├── depends on ──▶ crates/memnoth-cloud-client
  └── ... (31 total)

crates/* must never depend on CLI or on each other in cycles.
memnoth-cloud (private) depends on published CLI crates, never the reverse.
```

## Crate List

| Crate | Purpose |
|-------|---------|
| `memnoth-agent` | Agent orchestration, provider abstraction, delegation |
| `memnoth-auth` | Device flow auth, keyring token storage, OAuth |
| `memnoth-capability` | Capability detection and feature gating |
| `memnoth-cli` | CLI argument parsing, help generation, completions |
| `memnoth-cloud-client` | Public HTTP client for the control plane |
| `memnoth-codegraph` | Tree-sitter based code graph extraction |
| `memnoth-command` | CommandSpec, CommandRegistry, single source of truth |
| `memnoth-command-macros` | Derive macros for CommandSpec |
| `memnoth-context` | AppContext, config loading, checkpoint/compile/verify |
| `memnoth-coord` | Coordination primitives (claims, tasks, messaging) |
| `memnoth-docs` | Documentation generation and validation |
| `memnoth-embedding` | Embedding generation (native) |
| `memnoth-embedding-wasm` | Embedding generation (WASM fallback) |
| `memnoth-engine` | Core execution engine |
| `memnoth-ext` | Extension/plugin loading |
| `memnoth-harness-api` | Harness API client |
| `memnoth-ingest` | Data ingestion pipeline |
| `memnoth-lsp` | Language server protocol client |
| `memnoth-mcp` | MCP client/server: add, call, test, token, serve |
| `memnoth-mcp-auth` | Hosted MCP token claims, contextual auth |
| `memnoth-mcp-client` | Low-level MCP transport client |
| `memnoth-provider-config` | Provider configuration (API keys, endpoints) |
| `memnoth-provider-registry` | Provider discovery and registration |
| `memnoth-protocol-v2` | Protocol v2 message types |
| `memnoth-sandbox` | Shell sandbox: rules, approval, Windows/PowerShell |
| `memnoth-search` | Search index and query engine |
| `memnoth-session` | Session state machine, persistence |
| `memnoth-skills` | Skill loading, validation, execution |
| `memnoth-team` | Team/org types, grants, licensing |
| `memnoth-transport` | Transport layer abstraction |
| `memnoth-ui` | UI primitives (shared between CLI and TUI) |
| `memnoth-update` | Self-update check, download, verify |
| `memnoth-worktree` | Git worktree creation and management |

## Workspace Configuration

| File | Role |
|------|------|
| `Cargo.toml` | Root manifest: 31 members, 2 bin targets, features, deps |
| `rust-toolchain.toml` | Pins channel to `1.98.0` |
| `deny.toml` | Clippy lint allow/deny policy |
| `Cargo.lock` | Locked dependency versions |

## Feature Flags

| Feature | Effect |
|---------|--------|
| `graph-compression` | Enable code-graph compression (zstd) |

---

**See also:** [ARCHITECTURE.md](../ARCHITECTURE.md) for how crates connect to the binary.
