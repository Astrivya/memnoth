# tui/ — Terminal User Interface

The session screen. 257 files, ~3.9 MB, 1,042 test attributes. Layered: pure state + parser → event loop → drawing → overlays.

## Structure

```
tui/
├── mod.rs              Module root: event loop, include! fragments (96 lines)
├── entry_1/2/3.rs      Session entry, terminal setup, shell launch
├── input_1/2/3.rs      Key dispatch, composer decisions, shell rules
├── turn_1/2/3.rs       Turn submission, verb dispatch, task running
├── misc_1/2/3.rs       Graph status, persistence, shell execution
├── render.rs           Frame activation, overlay opening
├── tests.rs            TUI regression suite (118 KB)
│
├── app/                Pure half: state + line parser (no terminal I/O)
│   ├── types_1/2.rs    App struct, enums, state types
│   ├── parse_1..4.rs   Line parser: typed line → Verb
│   ├── session_1..3.rs Session load/save/switch
│   ├── state.rs        State transitions
│   ├── core.rs         Combined search, workspace files, shell tail
│   ├── input_1/2.rs    Input handling
│   ├── render_1/2.rs   Frame drawing helpers
│   └── tests.rs        Parser + state tests (119 KB)
│
├── commands/           /-command implementations (26 subcommands)
│   ├── brief, btw, checkpoint, compact, delegate, drift
│   ├── evidence, export, goal, handoff, impact, keymap
│   ├── lineage, merge, onboarding, plan, recap, receipt
│   ├── redo, rename, simulate, status, undo, usage, week, why
│
├── overlays/           Modal system (46 OverlayKind variants)
│   ├── mod.rs          Overlay trait, OverlayStack, factory
│   ├── graph/          Activity, live, memory, mission, popover, stats
│   ├── session/        Checkpoints, command_rows, help, questions, sessions
│   ├── settings/       Models, onboarding, permissions, theme_picker
│   ├── team/           Audit, cloud_form, connect, organization, teams
│   └── tools/          Context, diff, directory, dreaming, evidence, inbox, mcps, search, vault
│
├── panes/              Composable UI components
│   ├── transcript.rs   Main conversation view
│   ├── tasks.rs        Background task list
│   └── diff.rs         Per-hunk accept/reject
│
├── ui/                 Drawing only (no state decisions)
│   ├── chrome_1/2.rs   Whole-screen draw, header/footer
│   ├── transcript_1/2.rs  Body, progress, completions
│   ├── rail.rs         Persistent rail
│   └── tests.rs        Drawing tests (87 KB)
│
├── home.rs             Brief / home screen
├── slash.rs            / dropdown (with slash/ submodule parts)
├── theme.rs            Accessibility theme (with theme/ submodule parts)
├── keymap.rs           Key bindings, conflict detection
├── surface.rs          Surface enum, focus owner, back stack
├── rail.rs             Persistent rail (now, agents, team, work)
├── jobs.rs             Background jobs for the rail
├── login.rs            Sign-in from inside the session
├── markdown.rs         Inline markdown for transcript
├── syntax.rs           Quiet syntax tint
├── perf.rs             Frame instrumentation
├── tool_card.rs        Finished tool row rendering
├── graph_index.rs      Home screen live graph index
└── agents/             Child-agent UI (deck, detail, trace, timeline)
```

## Architecture

```mermaid
graph TD
    subgraph "Pure half (no terminal I/O)"
        APP["app/<br/>App struct, parser, state"]
    end

    subgraph "Event loop"
        ENTRY["entry_1/2/3.rs<br/>run(), terminal setup"]
        INPUT["input_1/2/3.rs<br/>key dispatch"]
        TURN["turn_1/2/3.rs<br/>submit, run_verb"]
        MISC["misc_1/2/3.rs<br/>graph, persist"]
    end

    subgraph "Drawing"
        UI["ui/<br/>chrome, transcript, rail"]
        PANES["panes/<br/>transcript, tasks, diff"]
        HOME["home.rs<br/>brief screen"]
    end

    subgraph "Overlays"
        STACK["OverlayStack<br/>46 kinds"]
        FACTORY["create_overlay(kind)"]
    end

    subgraph "Cross-cutting"
        THEME["theme.rs"]
        SLASH["slash.rs"]
        KEYMAP["keymap.rs"]
        SURFACE["surface.rs"]
    end

    ENTRY --> APP
    INPUT --> APP
    TURN --> APP
    TURN --> STACK
    APP --> UI
    APP --> PANES
    APP --> HOME
    STACK --> FACTORY
    UI --> THEME

    style APP fill:#e91e63,color:#fff
    style STACK fill:#2196f3,color:#fff
    style TURN fill:#9c27b0,color:#fff
```

## One Implementation, Two Doors

Slash commands build the same `Verb` the CLI parses, then run through `crate::commands::execute`:

```rust
// turn_3.rs
fn run_verb(app, ctx, prompt, verb: Verb) -> Result<Outcome, ErrorOutcome> {
    commands::execute(ctx, &verb)
}
```

`mn kg status` and `/kg status` cannot drift.

## include!() Pattern

Large modules are split into numbered fragments textually included into one module:

```rust
// tui/mod.rs
include!("entry_1.rs");
include!("entry_2.rs");
include!("entry_3.rs");
include!("input_1.rs");
// ... 13 total
```

This keeps one type namespace while staying under file-size limits.

## Overlay System

| Item | Description |
|------|-------------|
| `OverlayKind` | 46 variants, each documented with its slash command |
| `Overlay` trait | `kind`, `show`, `hide`, `handle_key`, `render`, `help_text`, `desired_height` |
| `OverlayStack` | Push/pop/top, key routing, mouse, paste, tick |
| `create_overlay(kind)` | Factory: single place to instantiate any overlay |
| `present(app, overlay)` | Show → on_open → adopt |

Every overlay must close on `Esc` (tested: `every_overlay_opens_and_closes_from_the_keyboard`).

## Command Rows

`tui/overlays/session/command_rows.rs` reads registry rows from `memnoth_command::CommandRegistry::build_command_rows` plus explicit `SessionAction` rows. One projection for palette, `/` dropdown, `/commands`, help overlay, and footer.

## Theme & Accessibility

`theme.rs`: `Palette` enum, `Tokens` struct, `ScreenReaderOutput`. Persisted via `[ui] theme` / `[ui] screen_reader` in config. Test: `theme_and_screen_reader_verbs_persist_to_config`.

## Terminal Safety

- Terminal always restored by a guard
- Model turns run on a worker thread reporting over a channel
- No timer redraw while idle

---

**See also:** [docs/src/tui.md](../../docs/src/tui.md) · [docs/concepts/tui_overlay.md](../../docs/concepts/tui_overlay.md)
