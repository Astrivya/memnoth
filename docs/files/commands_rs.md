# src/commands.rs — Dispatcher

`execute(ctx, verb)` — the single match that routes every `Verb` variant to its implementation. The TUI calls the same function for slash commands, so `mn kg status` and `/kg status` cannot drift.

**Location:** `src/commands.rs` · **Lines:** 2,648

## Signature

```rust
pub fn execute(ctx: &AppContext, verb: &Verb) -> Result<Outcome, ErrorOutcome>
```

## Routing Patterns

Three patterns are used across the 92 match arms:

### 1. Nested Sub-Action Match

The arg struct carries an action enum; the arm matches on it:

```rust
Verb::Session(args) => match &args.action {
    SessionCommand::Start(a)   => session_cmd::start(ctx, a),
    SessionCommand::Resume(a)  => session_cmd::resume(ctx, a),
    SessionCommand::List(a)    => session_cmd::list(ctx, a),
    // ... 13 variants
}
```

Used by: `Session`, `Vault` (~30), `Kg` (~24), `Mcp` (~22), `Auth`, `Sync`, `Teams`, `Team`, `Config`, `Completion`, `Skills`, `Connect`.

### 2. Direct Module Delegation

One-liner that calls the module's `run()`:

```rust
Verb::Ask(args)      => crate::ask::run(ctx, args),
Verb::Doctor(args)   => doctor::run(ctx, args),
Verb::Bench(args)    => bench::run(ctx, args),
Verb::Agents(args)   => agents::run(ctx, args),
// ... ~40 more
```

### 3. TUI Command Delegation

TUI-only verbs route to `crate::tui::commands::*`:

```rust
Verb::Checkpoint(a) => tui::commands::checkpoint::run(ctx, a),
Verb::Undo(a)       => tui::commands::undo::run(ctx, a),
Verb::Delegate(a)   => tui::commands::delegate::run(ctx, a),
// ... ~20 more
```

## Dispatch Diagram

```mermaid
graph TD
    EXEC["execute(ctx, verb)"] --> NESTED["Nested match<br/>Session, Vault, Kg, Mcp, Auth, …"]
    EXEC --> DIRECT["Direct delegation<br/>Ask, Doctor, Bench, Agents, …"]
    EXEC --> TUI["TUI commands<br/>Checkpoint, Undo, Delegate, …"]

    NESTED --> SESSION_MOD["session_cmd::*"]
    NESTED --> VAULT_MOD["vault::*"]
    NESTED --> KG_MOD["kg::*"]
    NESTED --> MCP_MOD["mcp::*"]

    DIRECT --> ASK_MOD["ask::run"]
    DIRECT --> DOCTOR_MOD["doctor::run"]
    DIRECT --> BENCH_MOD["bench::run"]

    TUI --> TUI_MOD["tui::commands::*"]

    style EXEC fill:#9c27b0,color:#fff
```

## Outcome Handling

Every arm returns `Outcome` (text + JSON) or `ErrorOutcome`. The dispatcher never prints — `output::emit()` in `lib.rs` handles formatting.

Some arms set `outcome.exit_code = ExitCode::Unexpected` when verification fails (e.g., `mcp doctor`, `mcp test`, `forget-proof` when `verified == false`).

## Private Helpers

| Helper | Purpose |
|--------|---------|
| `ensure_mcp_signed_in()` | Reuse stored credential or start device login once |
| `mcp_profile()` | Resolve `--profile` to `memnoth_capability::Profile` |
| `run_prefetch()` | Prefetch feature implementation |
| `run_watchdog()` | Watchdog feature implementation |
| `sync_conflict_log()` | Sync conflicts verb helper |
| `local_team_*()` | Local team namespace/inbox/attribution/memory/status |

---

**See also:** [docs/files/commands_rs.md](../../docs/files/commands_rs.md) · [docs/FLOW.md](../FLOW.md)
