# src/cli.rs — Verb Definitions

The command surface. One binary answers to every verb the product has; the shape here is the contract the rest of the crate is written against.

**Location:** `src/cli.rs` · **Lines:** 7,726

## Structure

```
cli.rs
├── Cli struct              Global flags + verb dispatch
├── FEATURES_DISPLAY_ORDER  = 1000 (Commands vs Features split)
├── root_command()          Help template generator
├── enum Verb               92 variants (12 core + 17 feature + 63 hidden)
└── *Args structs           One per verb, nested sub-action enums
```

## Cli Struct

```rust
#[derive(Debug, Parser)]
#[command(name = "memnoth", version, disable_help_subcommand = true,
         about = "Terminal agent, bi-temporal vault, code graph and MCP server")]
pub struct Cli {
    pub root:        Option<PathBuf>,  // --root DIR
    pub vault:       Option<PathBuf>,  // --vault PATH
    pub namespace:   String,           // --namespace NAME (default "default")
    pub json:        bool,             // --json
    pub quiet:       bool,             // --quiet
    pub trust_folder: bool,            // --trust-folder
    pub resume:      Option<String>,   // --resume NAME
    pub verb:        Option<Verb>,     // subcommand
}
```

All seven flags are `global = true` — valid before or after the verb.

`disable_help_subcommand = true` means `help` is a real `Verb::Help` variant, not clap's builtin. It requires a `CommandSpec` row like any other verb.

## Verb Enum

**92 variants total:**

| Group | Count | display_order | Rendered as |
|-------|-------|---------------|-------------|
| Core visible | 12 | default | `Commands:` section |
| Feature visible | 17 | `= 1000` | `Features:` section |
| Hidden | 63 | `hide = true` | Only in `mn help --all` |

### Core Verbs (12)

```
session    ask    vault    kg    mcp    auth
config     update completion  doctor  version  skills
```

### Feature Verbs (17)

```
incognito    context-access-audit    team-pack    counterfactual
team-context-search    glossary    expert-routing    exit-ramp
prefetch    watchdog    context-compile    context-verify
harness-compat-matrix    sync-conflicts    forget-proof
env    retrieval-experiments
```

### Hidden Verbs (63)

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

## root_command()

Builds the help template by partitioning subcommands:

```
display_order < 1000  →  Commands:
display_order >= 1000 →  Features (<count>):
```

Both sections sorted by `(display_order, name)`, names padded to shared width. The template is derived from the clap tree — a new `Verb` variant lands in the right section with no second list.

## Argument Structs

Lines 436–7,726 define `*Args` for every verb and nested sub-action enums:

| Enum | Variants |
|------|----------|
| `SessionCommand` | Start, Resume, List, Status, Stop, Effort, Replay, Attach, Handoff, FromClaude, FromCodex, FromOmp, Exec |
| `VaultCommand` | ~30 actions (init, status, sync, asof, history, remember, recall, backup, restore, …) |
| `KgCommand` | ~24 actions (index, status, impact, search, explore, refs, callers, …) |
| `McpCommand` | ~22 actions (serve, doctor, add, call, test, token, refresh, …) |

## Diagram

```mermaid
graph TD
    ARGV["argv"] --> CLI["Cli struct<br/>global flags + Verb"]
    CLI --> VERB["enum Verb<br/>92 variants"]
    VERB --> CORE["12 core verbs<br/>display_order < 1000"]
    VERB --> FEATURES["17 feature verbs<br/>display_order = 1000"]
    VERB --> HIDDEN["63 hidden verbs<br/>hide = true"]
    CORE --> ROOT_CMD["root_command()<br/>Commands: section"]
    FEATURES --> ROOT_CMD2["root_command()<br/>Features: section"]
    HIDDEN --> ALL["mn help --all"]

    style CLI fill:#2196f3,color:#fff
    style VERB fill:#e91e63,color:#fff
```

## Registry Parity

Every `Verb` variant must have a matching `CommandSpec` row in `crates/memnoth-command/`. Enforced by `validate_registry()` in `lib.rs` at startup and by `tests/registry_parity.rs`.

---

**See also:** [docs/files/cli_rs.md](../../docs/files/cli_rs.md) · [docs/concepts/verb.md](../../docs/concepts/verb.md)
