# Crates layer map

`CLI/crates/` holds the publishable engine and interface libraries for
Memnoth. Crate folders stay flat (`crates/<crate>/`) because Cargo, the
release scripts, tests, and the cloud control plane use those paths.

## Layers and dependency direction

Dependencies point inward only:

```
interface  ──▶  mcp  ──▶  core
```

- `core`: storage, graph, context, session, and supporting primitives.
- `mcp`: MCP protocol, transport, auth, and client libraries.
- `interface`: CLI command, agent, provider, update, auth, and UI libraries.

A `core` crate must not depend on an `mcp` or `interface` crate. An `mcp`
crate must not depend on an `interface` crate. Shared types move down a layer
instead of creating a cycle.

### Core

`memnoth-capability`, `memnoth-codegraph`, `memnoth-context`,
`memnoth-coord`, `memnoth-docs`, `memnoth-embedding`,
`memnoth-embedding-wasm`, `memnoth-engine`, `memnoth-ext`,
`memnoth-ingest`, `memnoth-lsp`, `memnoth-sandbox`, `memnoth-search`,
`memnoth-session`, `memnoth-skills`, `memnoth-worktree`

### MCP

`memnoth-harness-api`, `memnoth-mcp`, `memnoth-mcp-auth`,
`memnoth-mcp-client`, `memnoth-protocol-v2`, `memnoth-transport`

### Interface

`memnoth-agent`, `memnoth-auth`, `memnoth-cloud-client`,
`memnoth-command`, `memnoth-command-macros`, `memnoth-provider-config`,
`memnoth-provider-registry`, `memnoth-ui`, `memnoth-update`

## Publish rule

Crates that carry the public client contract or a public API omit
`publish = false` and are publishable. Product internals, proc-macro support,
and crates tied to a private implementation set `publish = false` explicitly.
Do not add a private dependency to a publishable crate. Keep
`memnoth-cloud-client` in `CLI/` per `OPEN_CORE.md`: the published client and
the OpenAPI document are the wire contract.

`memnoth-cloud` consumes `memnoth-mcp-auth` by path from the sibling checkout.
Do not move that crate to a physical subfolder without updating the cloud
repository in the same change.

## Module rule

Keep each crate's `src/` module files small and grouped by concern. Large
single-file crates split into root modules (`model`, `ops`, `view`, `tests`)
or per-module folders. Every crate has a `description` in its `Cargo.toml`.
