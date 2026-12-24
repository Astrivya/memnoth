# Command Registry Parity

How one `CommandSpec` drives CLI help, TUI palette, MCP tools, docs, completions, and man pages.

## The Problem

Without a single source of truth, the command surface drifts:

- CLI help shows a verb the TUI doesn't
- MCP tools list a command the docs don't document
- Completions suggest flags that don't exist

## The Solution

```mermaid
graph TD
    SPEC["CommandSpec<br/>crates/memnoth-command/"] --> REGISTRY["CommandRegistry<br/>build_p0_registry()"]
    REGISTRY --> CLI_HELP["CLI help<br/>root_command()"]
    REGISTRY --> TUI["TUI palette<br/>command_rows.rs"]
    REGISTRY --> MCP["MCP tools"]
    REGISTRY --> DOCS["Docs<br/>contract/command-surface.md"]
    REGISTRY --> COMPLETIONS["Shell completions"]
    REGISTRY --> MAN["Man page<br/>contract/memnoth.1"]
    REGISTRY --> JSON["contract/commands.json"]

    style SPEC fill:#4caf50,color:#fff
    style REGISTRY fill:#2196f3,color:#fff
```

## Parity Gate

`validate_registry()` in `lib.rs` runs at every startup:

```
clap verbs  ──must match──▶  CommandSpec rows
CommandSpec rows  ──must match──▶  clap verbs
```

| Direction | Failure message |
|-----------|-----------------|
| Extra in clap | `registry mismatch: these verbs parse but have no CommandSpec row: ...` |
| Extra in registry | `...these registry rows name no verb in src/cli.rs: ...` |

Either direction → exit 1 with diff.

## Test: registry_parity.rs

```rust
#[test]
fn every_verb_clap_parses_has_a_command_spec_row() {
    // Collect clap subcommand names
    // Collect CommandSpec cli_path.first() values
    // Assert sets are equal
}
```

**`help` is not exempt.** Clap's builtin help is disabled; `Verb::Help` is a real hidden command requiring a row.

## CommandSpec Structure

```rust
struct CommandSpec {
    id: String,           // "session.start"
    cli_path: Vec<String>, // ["session", "start"]
    handler: String,      // Handler identifier
    json_output: bool,    // Supports --json
    min_version: String,  // Minimum version
    // ... display order, danger level, auth requirements
}
```

## Adding a Verb

```
1. Add Verb variant in src/cli.rs
2. Add *Args struct in src/cli.rs
3. Add match arm in commands.rs::execute()
4. Add CommandSpec row in crates/memnoth-command/
5. registry_parity test fails until 4 is done
6. root_command() auto-places in Commands: or Features: section
7. TUI palette picks it up automatically
8. Completions regenerate from clap tree
```

**No second list to maintain.**

## contract/commands.json

Generated dump of the registry:

```json
{
  "command_count": 220,
  "commands": [
    {
      "id": "session.start",
      "cli_path": ["session", "start"],
      "handler": "session_cmd::start",
      "json_output": true,
      "min_version": "0.1.0"
    }
  ]
}
```

Used by the web app for docs generation.

## Related

- [verb.md](verb.md) — the Verb enum
- [../files/cli_rs.md](../files/cli_rs.md) — cli.rs documentation
- [../files/lib_rs.md](../files/lib_rs.md) — validate_registry() details
