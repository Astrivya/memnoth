# src/setup.rs — First-Run Wizard

`mn setup` — interactive first-run setup. Eight steps, each skippable.

**Location:** `src/setup.rs` · **Lines:** 1,007

## Steps

| Step | What it does |
|------|-------------|
| `Vault` | Creates `~/.memnoth/vault.db` if missing |
| `Graph` | Runs `kg::index` for `.memnoth/graph.db` |
| `Auth` | Checks `memnoth_auth::account_key_sync()` / `MEMNOTH_API_KEY` / provider key env vars. `--yes` never signs in |
| `Mcp` | Checks `ctx.mcp_binary()` |
| `Completions` | `CompletionDecision::{AlreadyInstalled, Install, Decline}` — same code path as `mn doctor --fix` |
| `Provider` | `default_provider_kind` → `"openai"` / `"kilo"` / `"anthropic"` from env keys. Never writes the retired `"memnoth"` kind. `--yes` never guesses |
| `Config` | Writes `~/.memnoth/config.toml` only when dirty |
| `Sandbox` | `memnoth_sandbox::profiles::load_sandbox_config` + `BackendPlan::build` + `status::status` |

## Skip Flags

```
--skip vault,graph,auth,mcp,completions,provider,config,sandbox
```

## State

```rust
struct SetupState {
    skipped: Vec<String>,
    completed: Vec<String>,
    notes: Vec<String>,
    config_dirty: bool,
    config: Config,
    yes: bool,
    quiet: bool,  // implied by --json
}
```

## Verdict

- `ready_steps` / `not_ready_steps`
- `build_verdict_text()` → `ready: … — next: mn doctor` / `not ready: … — <reason>`
- `render_setup_progress()` → `setup: {done}/{total} ({pct}%) {proved|unproved}`

`proved` = a host config `server/discover` actually answered.

## MCP Wizard

`--wizard` flag: host-selection flow through `wizard::{build_rows, run_menu, selected_rows, plan_text, apply_selected, dry_run_report}` with `--dry-run`.

## Tests

6 unit tests: retired-kind guard, skip names, idempotent completion decision, verdict contents, summary, exact/overflow-safe progress rendering.

---

**See also:** [docs/files/setup_rs.md](../../docs/files/setup_rs.md)
