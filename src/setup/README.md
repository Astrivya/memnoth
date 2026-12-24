# setup/ — First-Run Wizard

`mn setup` — interactive first-run setup. Eight steps, each skippable. Three front ends: default CLI, `--wizard` (host selection), `--web` (loopback HTTP console).

## Files

```
setup/
├── ../setup.rs     Step machine, verdict, summary (module root, ~1,007 lines)
├── wizard.rs       Line-oriented host-selection menu (827 lines)
└── web.rs          Loopback-only HTTP console (856 lines)
```

Note: the module root is `src/setup.rs`, not `src/setup/mod.rs`.

## Steps

| Step | What it does | Skippable |
|------|-------------|-----------|
| Vault | Creates `~/.memnoth/vault.db` if missing | `--skip vault` |
| Graph | Runs `kg::index` for `.memnoth/graph.db` | `--skip graph` |
| Auth | Checks key sync / API key / provider keys. `--yes` never signs in | `--skip auth` |
| Mcp | Checks `ctx.mcp_binary()` | `--skip mcp` |
| Completions | Same code path as `mn doctor --fix` | `--skip completions` |
| Provider | Resolves from env keys. Never writes retired `"memnoth"` kind | `--skip provider` |
| Config | Writes `~/.memnoth/config.toml` only when dirty | `--skip config` |
| Sandbox | Loads sandbox config, builds backend plan | `--skip sandbox` |

## Architecture

```mermaid
graph TD
    SETUP["setup.rs<br/>run(ctx, args)"] --> WEB{"args.web?"}
    WEB -->|yes| WEBRUN["web.rs<br/>loopback HTTP"]
    WEB -->|no| STEPS["8-step machine"]
    STEPS --> WIZARD{"args.wizard?"}
    WIZARD -->|yes| WIZARDRUN["wizard.rs<br/>host selection"]
    WIZARD -->|no| DEFAULT["Default CLI flow"]
    DEFAULT --> VERDICT["build_verdict_text()"]
    WIZARDRUN --> VERDICT
    WEBRUN --> VERDICT

    style SETUP fill:#2196f3,color:#fff
    style WEBRUN fill:#ff9800,color:#fff
    style WIZARDRUN fill:#4caf50,color:#fff
```

## Wizard Invariants

1. Detection only sorts/badges rows — every `ClientKind::ALL` host is offered
2. Verdict is never "configured" — only `server/discover` proof yields `registered`, else `needs restart`
3. `dry_run` writes nothing
4. `redact()` strips bearer tokens and JWTs from all output

## Web Console Invariants

1. Binds `127.0.0.1:0` only (ephemeral port)
2. Refuses any non-localhost `Host` header before routing (DNS-rebinding defense)
3. Never puts a token/key/env value in a URL or HTML — every string goes through `redact`
4. Only ever calls `wizard::apply_selected` for writes

## Progress Rendering

```
setup: {done}/{total} ({pct}%) {proved|unproved}
```

`proved` = a host config `server/discover` actually answered.

---

**See also:** [docs/src/setup.md](../../docs/src/setup.md)
