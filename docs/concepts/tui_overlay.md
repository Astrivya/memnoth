# TUI Overlay Architecture

The modal system: `Overlay` trait, `OverlayStack`, 46 kinds, and the command projection that keeps every surface in sync.

## Overlay System

```mermaid
graph TD
    STACK["OverlayStack"] --> TRAIT["trait Overlay"]
    TRAIT --> CONCRETE["Concrete overlays<br/>46 kinds"]
    FACTORY["create_overlay(kind)"] --> CONCRETE
    PRESENT["present(app, overlay)"] --> STACK

    STACK --> KEY["handle_key()"]
    STACK --> MOUSE["handle_mouse()"]
    STACK --> RENDER["render()"]
    STACK --> TICK["on_tick()"]

    style STACK fill:#2196f3,color:#fff
    style TRAIT fill:#e91e63,color:#fff
    style FACTORY fill:#4caf50,color:#fff
```

## Overlay Trait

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
    // ... default no-op implementations for optional methods
}
```

## OverlayAction

| Variant | Effect |
|---------|--------|
| `Close` | Close current overlay |
| `CloseAll` | Close entire stack |
| `Push(kind)` | Open new overlay on top |
| `Replace(kind)` | Swap current for new |
| `None` | No change |

## OverlayKind (46 variants)

| Category | Kinds |
|----------|-------|
| **Session** | Sessions, Checkpoints, Rewind, Transcript, Dossier |
| **Search** | Search, Context, Diff, Directory |
| **Models** | Models, Mcps, Permissions, Questions |
| **Team** | Teams, Organization, Connect, Invite, KeyCreate, Audit |
| **Activity** | Activity, Mission, Inbox, Stats, Evidence |
| **Settings** | ThemePicker, Onboarding, ProviderKey |
| **Special** | Help, Feedback, Popover, Deck, Focus, Trace, Dreaming, Goal, Plan, ExitRamp, ContextVerify |

## OverlayStack Operations

| Method | Purpose |
|--------|---------|
| `push(kind)` | Open overlay |
| `pop()` | Close top |
| `top_mut()` | Mutate top overlay |
| `handle_key(key)` | Route key to top |
| `handle_mouse(mouse)` | Route mouse |
| `render(frame, area)` | Render stack |
| `tick()` | Advance animations |
| `help_text()` | Help for top overlay |

## Command Projection

`tui/overlays/session/command_rows.rs` — **one projection, every surface**:

```mermaid
graph LR
    REGISTRY["memnoth_command::CommandRegistry<br/>build_command_rows()"] --> ROWS["CommandRow[]"]
    SESSION_ACTIONS["SessionAction rows<br/>(no CLI counterpart)"] --> ROWS
    ROWS --> PALETTE["Palette"]
    ROWS --> SLASH["/ dropdown"]
    ROWS --> COMMANDS["/commands"]
    ROWS --> HELP["Help overlay"]
    ROWS --> FOOTER["Footer"]

    style ROWS fill:#9c27b0,color:#fff
```

**Reconciliation test:** `offered + skipped == total`. Every registry row marked for the palette appears exactly once.

## Theme System

```rust
enum Palette { ... }        // Color scheme
struct Tokens { ... }       // Semantic tokens
struct ScreenReaderOutput { ... }  // Screen reader format
```

Persisted via config:
- `[ui] theme` — palette name
- `[ui] screen_reader` — screen reader mode

Test: `theme_and_screen_reader_verbs_persist_to_config`

## include!() Pattern

Large overlay modules split into parts:

```rust
// overlays/mcps.rs
include!("mcps/actions.rs");
include!("mcps/core_1.rs");
include!("mcps/core_2.rs");
include!("mcps/overlay_impl_1.rs");
include!("mcps/overlay_impl_2.rs");
include!("mcps/view.rs");
```

One type namespace, manageable file sizes.

## Terminal Safety

- Terminal always restored by guard
- Model turns on worker thread, reporting over channel
- No timer redraw while idle

## Tests

| Test | Asserts |
|------|---------|
| `every_overlay_opens_and_closes_from_the_keyboard` | Esc closes all 36 kinds |
| `every_overlay_survives_navigation_keys_before_anything_is_loaded` | No crash on empty state |
| `tab_fills_the_prompt_and_enter_runs_it` | `/help` types correctly |
| `a_slash_opens_the_dropdown_and_the_arrows_walk_it` | Arrows walk list, prompt stays `/` |

## Related

- [../src/tui.md](../src/tui.md) — centralized TUI reference
- [../src/tui/README.md](../../src/tui/README.md) — inline docs
