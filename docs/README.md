# memnoth CLI — Documentation

Complete structural and architectural reference for the `memnoth` / `mn` command-line interface.

## Contents

| Document | Description |
|----------|-------------|
| [ARCHITECTURE.md](ARCHITECTURE.md) | System design, component map, dependency graph |
| [FLOW.md](FLOW.md) | Command execution path from argv to exit code |
| [src/](src/README.md) | Folder-by-folder breakdown of `src/` |
| [concepts/](concepts/README.md) | Deep dives into core abstractions |
| [files/](files/README.md) | Individual file documentation |
| [crates/](crates/README.md) | Workspace crate reference |

## Inline Documentation

Every folder under `src/` contains a `README.md` alongside its source files. These provide local context — file lists, key types, and cross-references — without requiring navigation away from the code.

```
src/
├── agent/README.md
├── bench/README.md
├── code/README.md
├── context/README.md
├── evidence/README.md
├── features/README.md
├── integrations/README.md
├── kg/README.md
├── mcp/README.md
├── platform/README.md
├── session/README.md
├── setup/README.md
├── sync/README.md
├── team/README.md
├── tui/README.md
└── vault/README.md
```

Each inline README links to its corresponding page here for deeper analysis.

## Scope

All documentation covers public, open-source code only (Apache-2.0). No private control-plane internals, pricing logic, entitlement decisions, or tenant-specific implementation details are included.

## Repository Layout

```
CLI/
├── src/                  Core source tree
├── crates/               31 workspace crates
├── tests/                Integration tests (150+ files)
├── scripts/              Build, release, install
├── contract/             Command surface + OpenAPI contract
├── completions/          Shell completions
├── packaging/            Homebrew, MSI, Winget
├── skills/               Agent skill definitions
├── fuzz/                 LibFuzzer targets
├── docs/                 This documentation
├── Cargo.toml            Workspace manifest
├── rust-toolchain.toml   Toolchain pin (1.98.0)
└── deny.toml             Clippy lint policy
```
