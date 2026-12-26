<p align="center">
  <img src="assets/mn-mark.png" width="88" alt="Memnoth" />
</p>

<h1 align="center">memnoth</h1>

<p align="center">
  A terminal coding agent that remembers <em>when</em> things were true.
</p>

<p align="center">
  <a href="#install"><u>Install</u></a> ·
  <a href="#quickstart"><u>Quick start</u></a> ·
  <a href="#memory-graph-and-mcp"><u>Memory &amp; MCP</u></a> ·
  <a href="#safety-agents-and-commands"><u>Safety</u></a> ·
  <a href="#this-build"><u>This build</u></a> ·
  <a href="#contributing-and-license"><u>Contributing</u></a> ·
  <a href="#built-together"><u>Contributors</u></a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/license-Apache--2.0-007ec6?style=flat" alt="License: Apache-2.0" />
  <img src="https://img.shields.io/badge/language-Rust%202024-ff5a1f?style=flat" alt="Language: Rust 2024" />
  <img src="https://img.shields.io/badge/storage-SQLite-007ec6?style=flat" alt="Storage: SQLite" />
  <img src="https://img.shields.io/badge/MCP-local%20stdio-2ea043?style=flat" alt="MCP: local stdio" />
</p>

<p align="center">
  <img src="assets/hero.gif" alt="Memnoth terminal answers a question about the retry cap using local MCP tools for vault, team, project, and file context." width="860" />
</p>

Memnoth is a local-first terminal agent with dated memory and a local code graph. It works offline without an account. Models are bring-your-own-key; the optional cloud adds encrypted sync and shared teams.

**Why:** corrections keep history, local answers work without a model, writes wait for approval, and your data stays on your machine.

## Install

```bash
# Linux, macOS, Git Bash, WSL
curl -fsSL https://memnoth.astrivya.ai/install | bash
# Windows PowerShell
irm https://memnoth.astrivya.ai/install.ps1 | iex
# npm or Bun
npm install --global @astrivya/memnoth
bun add -g @astrivya/memnoth
```

This adds `memnoth`, `mn`, and `memnoth-mcp` to `PATH`. Releases from 0.3.0 are signed. `memnoth update` verifies before replacing, and `--rollback` restores the previous pair. Standalone MCP: `@astrivya/memnoth-mcp@latest`.

## Quickstart

```bash
memnoth doctor        # check this machine
memnoth vault init    # create the vault, once
memnoth kg index      # index this workspace
memnoth               # start the session
```

Inside the session, type `/` or press `Ctrl+K` to search commands. `/help` opens help. No API key is needed for local answers. Set `MEMNOTH_API_KEY` for model turns.

| Task | In TUI | In shell |
| --- | --- | --- |
| Recall a memory | `/vault recall retries` | `memnoth vault recall retries` |
| Ask what was true | `/vault asof --at 2026-09-01` | `memnoth vault asof --at 2026-09-01` |
| Check change impact | `/kg impact PaymentRetrier` | `memnoth kg impact PaymentRetrier` |
| Check MCP | `/mcp doctor` | `memnoth mcp doctor` |
| List sessions | `/sessions` | `memnoth session list` |

Keys: `Ctrl+1`–`Ctrl+8` switch panes; `Alt+A` Agent Deck; `Alt+T` Trace; `Esc` closes or clears; `!cmd` runs under policy; `Ctrl+D` exits.

## Memory, graph, and MCP

A memory has a `valid_from` and `valid_to` window. A correction closes the old window and opens a new one. `asof --at` asks what was true; `asof --knew` asks what the vault knew then.

```bash
memnoth vault remember auth --kind decision "Sessions expire after 15 minutes"
memnoth vault correct auth --reason "PCI scope changed" --summary "Sessions expire after 30 minutes"
memnoth vault history auth
memnoth vault asof --at 2026-09-01
```

`forget`, `gc`, and `prune` need `--apply`. Retractions need `--reason`. `restore` checks the backup first.

`memnoth kg index` builds a local code graph of files, declarations, and mentions. It is incremental and safe to delete.

```bash
memnoth kg index
memnoth kg impact PaymentRetrier
memnoth kg semdiff main HEAD
memnoth kg viz
```

```bash
memnoth mcp add --local --clients claude,cursor,codex,zed,opencode,vscode,gemini
memnoth mcp doctor
```

Local MCP is read-only unless you pass `--allow-writes`. It is free and unlimited, and every connected agent reads the same local vault and code graph. Other clients can run `npx -y @astrivya/memnoth-mcp@latest`. Hosted MCP is optional and metered; local MCP stays free.

<p align="center">
  <img src="assets/mcp.gif" alt="Claude Code, Codex, and OpenCode get consistent answers from one local Memnoth MCP server and its shared vault, code graph, and team context." width="860" />
</p>

## Safety, agents, and commands

New sessions start in **Ask** mode: writes and commands wait for approval. **Plan** mode is read-only. Path confinement protects `.git/` and `.memnoth/`. Command policy sets `allow`, `ask`, or `deny`. Process isolation uses `bwrap` on Linux and native confinement on macOS; Windows uses policy only. Every turn records a receipt.

- `delegate <name> <task>` runs scoped child agents through a configured provider. Both `memnoth delegate` (headless one-shot) and the in-session `delegate` tool use the same loop. Agent specs live in `~/.memnoth/agents/` or `<project>/.memnoth/agents/`.
- `worktree`, `batch`, and `parallel` isolate parallel work. `skills` adds workflows. `automation` installs hooks and CI steps.

`memnoth help --all` lists every command. `memnoth <group> --help` shows current options. Main areas: `session`, `vault`, `kg`, `mcp`, `agents`, `teams`, `org`, `projects`, `sync`, and `config`.

Global flags: `--root`, `--vault`, `--namespace`, `--json`, `--quiet`, `--trust-folder`, and `--resume`. With `--json`, commands return `{ok, command, version, data}`. Errors add `error` and `code` and exit non-zero.

```bash
memnoth auth login          # optional account
memnoth sync now            # encrypted vault sync; phrase is never stored
memnoth sync now --project <id>  # project-scoped encrypted snapshot (or --team <id>)
memnoth team                # local team commands, no account needed
```

<p align="center">
  <img src="assets/teams.gif" alt="Memnoth teams grant project access, search team context across repositories, and keep an audit trail." width="860" />
</p>

Settings live in `~/.memnoth/config.toml`. Provider keys use the environment or the OS keyring, never this file. `/models` lists models and prices, and saves a new choice without restart. Beta telemetry is `metadata-only`; it never sends vault content, prompts, or file content. Turn it off with `memnoth telemetry off`, or run `memnoth privacy show-data` to list outbound fields.

## This build

- Session, vault, code graph, and `doctor` are complete. Vault and graph answers need no provider.
- The code graph is a structural v1 index with lexical precision. It does not resolve types or prove call edges.
- `delegate` and Agent Deck need a provider. `memnoth delegate <name> <task>` runs a one-shot subagent headlessly; writes that need approval are refused because there is no interactive approver. `memnoth agents run` is **not implemented yet** and fails closed without recording a task. Worktree isolation is not wired, and Deck merge prints guidance only.
- Hosted MCP is separate from the local vault and graph. Synced project graph snapshots are not queryable there. `memnoth doctor` lists what is missing.

## Contributing and license

```bash
git clone https://github.com/astrivya/memnoth && cd memnoth
cargo test --workspace --locked
cargo fmt --all -- --check && cargo clippy --workspace --all-targets --all-features -- -D warnings
```

Requires stable Rust (edition 2024). Sign commits with `git commit -s`; the DCO is in `DCO.md`. Open an issue before new commands or changes to credentials, updates, sandboxes, or file writes. See `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, `OPEN_CORE.md`, and `SECURITY.md`.

Apache-2.0, as declared in `Cargo.toml`.

## Built together

Every contribution makes Memnoth better.

<p align="center">
  <a href="https://github.com/astrivya/memnoth/graphs/contributors">
    <img src="https://raw.githubusercontent.com/astrivya/memnoth/contributors/contributors.svg" alt="Memnoth contributors" />
  </a>
</p>
