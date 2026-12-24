# Verb — The Command Enum

92 variants defining every command the CLI can parse. The single source of truth for CLI, TUI, MCP, docs, and completions.

## Overview

```mermaid
graph TD
    VERB["enum Verb<br/>92 variants"] --> CORE["12 core verbs<br/>display_order < 1000"]
    VERB --> FEATURES["17 feature verbs<br/>display_order = 1000"]
    VERB --> HIDDEN["63 hidden verbs<br/>hide = true"]

    CORE --> HELP["Commands: section<br/>mn --help"]
    FEATURES --> HELPF["Features: section<br/>mn --help"]
    HIDDEN --> ALL["mn help --all"]

    style VERB fill:#e91e63,color:#fff
    style CORE fill:#2196f3,color:#fff
    style FEATURES fill:#ff9800,color:#fff
```

## Core Verbs (12)

| Verb | Args struct | Description |
|------|-------------|-------------|
| `session` | `SessionArgs` | Start, resume, list, stop sessions |
| `ask` | `AskArgs` | Headless single-turn query |
| `vault` | `VaultArgs` | 30 temporal vault operations |
| `kg` | `KgArgs` | 24 code graph operations |
| `mcp` | `McpArgs` | 22 MCP client operations |
| `auth` | `AuthArgs` | Device flow login/logout |
| `config` | `ConfigArgs` | get/set/list/edit config |
| `update` | `UpdateArgs` | Self-update, install, uninstall |
| `completion` | `CompletionArgs` | Generate shell completions |
| `doctor` | `DoctorArgs` | Environment diagnostics |
| `version` | `VersionArgs` | Print version |
| `skills` | `SkillArgs` | Manage agent skills |

## Feature Verbs (17)

```
incognito            context-access-audit    team-pack
counterfactual       team-context-search     glossary
expert-routing       exit-ramp               prefetch
watchdog             context-compile         context-verify
harness-compat-matrix  sync-conflicts       forget-proof
env                  retrieval-experiments
```

All carry `#[command(display_order = 1000)]`.

## Hidden Verbs (63)

Appear only in `mn help --all`:

```
import    sync    teams    team    cloud    install    uninstall
setup    help    schema    receipt    audit    telemetry    privacy
billing    projects    keys    org    open    set-theme
set-screen-reader    feedback    connect    automation
commit-msg    worktree    batch    parallel    docs    serve
watch    bench    agents    demo    checkpoint    undo    redo
delegate    merge    handoff    compact    btw    recap
export    rename    keymap    onboarding    brief    acp
extension    drift    simulate    lineage    why    impact
plan    goal    sandbox    budget    trust    evidence
cd    pwd
```

## Global Flags

Defined on `Cli`, apply to every verb:

| Flag | Type | Effect |
|------|------|--------|
| `--root` | `Option<PathBuf>` | Override workspace root |
| `--vault` | `Option<PathBuf>` | Override vault path |
| `--namespace` | `String` | Vault namespace (default `"default"`) |
| `--json` | `bool` | JSON output |
| `--quiet` | `bool` | Suppress non-essential output |
| `--trust-folder` | `bool` | Auto-trust current folder |
| `--resume` | `Option<String>` | Resume named session |

All `global = true` — valid before or after the verb.

## help Is a Real Verb

```rust
#[command(disable_help_subcommand = true)]
```

Clap's builtin help is disabled. `Verb::Help` is a real hidden variant requiring a `CommandSpec` row like any other verb.

## Adding a New Verb

```
1. Add variant to enum Verb in src/cli.rs
2. Add *Args struct in src/cli.rs
3. Add match arm in commands.rs::execute()
4. Add CommandSpec row in crates/memnoth-command/
5. registry_parity test fails until 4 is done
6. root_command() automatically places it in the right section
```

No second list to maintain — the help template is derived from the clap tree.

## Related

- [registry_parity.md](registry_parity.md) — how one spec drives all surfaces
- [../files/cli_rs.md](../files/cli_rs.md) — full file documentation
- [../files/commands_rs.md](../files/commands_rs.md) — dispatcher details
