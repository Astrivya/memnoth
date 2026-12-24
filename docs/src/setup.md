# setup/ — Centralized Reference

Deep-dive companion to [src/setup/README.md](../../src/setup/README.md).

## Three Front Ends

```mermaid
graph TD
    RUN["setup.rs :: run(ctx, args)"] --> WEB{"args.web?"}
    WEB -->|yes| WEBRUN["web.rs<br/>loopback HTTP console"]
    WEB -->|no| WIZARD{"args.wizard?"}
    WIZARD -->|yes| WIZARDRUN["wizard.rs<br/>host selection menu"]
    WIZARD -->|no| CLI["Default CLI flow<br/>8 steps"]

    WEBRUN --> VERDICT["build_verdict_text()"]
    WIZARDRUN --> VERDICT
    CLI --> VERDICT

    style RUN fill:#2196f3,color:#fff
    style WEBRUN fill:#ff9800,color:#fff
    style WIZARDRUN fill:#4caf50,color:#fff
```

## Step Details

| Step | Action | Failure mode |
|------|--------|-------------|
| Vault | Create `~/.memnoth/vault.db` if missing | Already exists → skip |
| Graph | `kg::index` for `.memnoth/graph.db` | Index error → note |
| Auth | Check key sync / API key / provider keys | `--yes` → never signs in |
| Mcp | Check `ctx.mcp_binary()` | Not found → note |
| Completions | Same path as `mn doctor --fix` | Decline → skip |
| Provider | Resolve from env keys | `--yes` → never guesses |
| Config | Write `~/.memnoth/config.toml` | Only when dirty |
| Sandbox | Load config + build backend plan | Reports `enforced` vs `policy-checked` |

## Wizard Invariants

1. Every `ClientKind::ALL` host is offered (detection only sorts/badges)
2. Verdict never says "configured" — only `server/discover` proof yields `registered`
3. `dry_run` writes nothing
4. `redact()` strips bearer tokens and JWTs

## Web Console Security

| Rule | Mechanism |
|------|-----------|
| Loopback only | `127.0.0.1:0` (ephemeral port) |
| DNS-rebinding defense | Non-localhost `Host` refused before routing |
| No secrets in output | Every string through `redact()` |
| Writes via wizard only | Only calls `wizard::apply_selected` |

Routes: `GET /api/state`, `POST /api/apply`, `POST /api/clear`, `POST /api/shutdown`

## Provider Guard

```rust
// setup.rs — never writes the retired kind
fn default_provider_kind() -> &'static str {
    // "openai" | "kilo" | "anthropic" from env keys
    // NEVER "memnoth" (retired managed inference)
}
```

Test: `setup_never_writes_a_retired_managed_inference_kind`

## Progress

```
setup: {done}/{total} ({pct}%) {proved|unproved}
```

`proved` = a host config `server/discover` actually answered.

## Shared Lock

```rust
pub(crate) static HOME_ENV_LOCK: Mutex<()>
```

One shared lock for all HOME/USERPROFILE test guards in the workspace.

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/setup/README.md](../../src/setup/README.md)
