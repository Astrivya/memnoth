# tui/ — Centralized Reference

Deep-dive companion to [src/tui/README.md](../../src/tui/README.md).

## Layer Architecture

```mermaid
graph TD
    subgraph "Layer 1: Pure state + parser (no terminal I/O)"
        APP["app/<br/>App struct, Parsed enum, line parser"]
    end

    subgraph "Layer 2: Event loop"
        ENTRY["entry_1/2/3.rs<br/>run(), terminal setup"]
        INPUT["input_1/2/3.rs<br/>key dispatch, composer"]
        TURN["turn_1/2/3.rs<br/>submit, run_verb"]
        MISC["misc_1/2/3.rs<br/>graph, persist"]
        RENDER["render.rs<br/>frame activation"]
    end

    subgraph "Layer 3: Drawing"
        UI["ui/<br/>chrome, transcript, rail"]
        PANES["panes/<br/>transcript, tasks, diff"]
        HOME["home.rs<br/>brief screen"]
        SYNTAX["syntax.rs, markdown.rs"]
    end

    subgraph "Layer 4: Overlays"
        STACK["OverlayStack<br/>46 kinds"]
        TRAIT["Overlay trait"]
        FACTORY["create_overlay(kind)"]
    end

    subgraph "Cross-cutting"
        THEME["theme.rs<br/>Palette, Tokens"]
        SLASH["slash.rs<br/>/ dropdown"]
        KEYMAP["keymap.rs<br/>bindings"]
        SURFACE["surface.rs<br/>focus, back stack"]
        JOBS["jobs.rs<br/>background jobs"]
        RAIL["rail.rs<br/>persistent rail"]
        PERF["perf.rs<br/>frame timing"]
    end

    ENTRY --> APP
    INPUT --> APP
    TURN --> APP
    TURN --> STACK
    APP --> UI
    APP --> PANES
    APP --> HOME
    STACK --> TRAIT
    TRAIT --> FACTORY
    UI --> THEME

    style APP fill:#e91e63,color:#fff
    style STACK fill:#2196f3,color:#fff
    style TURN fill:#9c27b0,color:#fff
```

## One Implementation, Two Doors

```
CLI:  mn kg status  →  clap parses Verb::Kg  →  commands::execute()
TUI:  /kg status    →  parser builds Verb::Kg  →  commands::execute()
                                    ↑
                        Same Verb, same dispatcher
```

`mn kg status` and `/kg status` cannot drift.

## Overlay System

### OverlayKind (46 variants)

| Category | Kinds |
|----------|-------|
| **Session** | Sessions, Checkpoints, Rewind, Transcript, Dossier |
| **Search** | Search, Context, Diff, Directory |
| **Models** | Models, Mcps, Permissions, Questions |
| **Team** | Teams, Organization, Connect, Invite, KeyCreate, Audit |
| **Activity** | Activity, Mission, Inbox, Stats, Evidence |
| **Settings** | ThemePicker, Onboarding, ProviderKey |
| **Special** | Help, Feedback, Popover, Deck, Focus, Trace, Dreaming, Goal, Plan, ExitRamp, ContextVerify |

### Overlay Trait

```rust
pub trait Overlay: Debug + Send {
    fn kind(&self) -> OverlayKind;
    fn is_visible(&self) -> bool;
    fn show(&mut self);
    fn on_open(&mut self, app: &mut App);
    fn hide(&mut self);
    fn handle_key(&mut self, key: KeyEvent) -> OverlayAction;
    fn handle_mouse(&mut self, mouse: MouseEvent) -> OverlayAction;
    fn render(&mut self, frame: &mut Frame, area: Rect);
    fn help_text(&self) -> Vec<String>;
    fn desired_height(&self) -> u16;
    // ... with default no-op implementations
}
```

### OverlayStack

Push/pop/top, key routing, mouse, paste, tick, render. `create_overlay(kind)` is the single factory.

**Test:** `every_overlay_opens_and_closes_from_the_keyboard` — Esc must close every one of 36 kinds.

## include!() Pattern

Large modules split into numbered fragments:

```rust
// tui/mod.rs
include!("entry_1.rs");
include!("entry_2.rs");
include!("entry_3.rs");
include!("input_1.rs");
include!("input_2.rs");
include!("input_3.rs");
include!("turn_1.rs");
include!("turn_2.rs");
include!("turn_3.rs");
include!("misc_1.rs");
include!("misc_2.rs");
include!("misc_3.rs");
include!("render.rs");
```

One type namespace, file sizes stay manageable.

## Command Rows

`tui/overlays/session/command_rows.rs`:

- Reads `memnoth_command::CommandRegistry::build_command_rows`
- Adds explicit `SessionAction` rows (no CLI counterpart)
- One projection for: palette, `/` dropdown, `/commands`, help overlay, footer
- Reconciliation test: `offered + skipped == total`

## Theme Persistence

| Key | Value |
|-----|-------|
| `[ui] theme` | Palette name |
| `[ui] screen_reader` | Screen reader mode |

Test: `theme_and_screen_reader_verbs_persist_to_config`

## Terminal Safety

- Terminal restored by guard (always)
- Model turns on worker thread, reporting over channel
- No timer redraw while idle

## Test Counts

| Location | Tests |
|----------|-------|
| `tui/tests.rs` | 118 KB |
| `app/tests.rs` | 119 KB |
| `ui/tests.rs` | 87 KB |
| `home/tests.rs` | 23 |
| `slash.rs` | ~15 |
| `theme.rs` | ~60 |
| **Total** | **1,042 test attributes** |

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/tui/README.md](../../src/tui/README.md) · **Concept:** [tui_overlay.md](../concepts/tui_overlay.md)
