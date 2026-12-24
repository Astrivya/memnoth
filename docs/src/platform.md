# platform/ — Centralized Reference

Deep-dive companion to [src/platform/README.md](../../src/platform/README.md).

## File Inventory (28 files)

| File | Lines | Category |
|------|-------|----------|
| `output.rs` | 1,139 | **Core contract** — Outcome, ErrorOutcome, ErrorCode |
| `auth.rs` | 1,538 | Device flow auth |
| `doctor.rs` | 2,221 | Diagnostics aggregator |
| `update_cmd.rs` | 1,926 | Self-update, install, uninstall |
| `config_cmd.rs` | 1,204 | config get/set/list/edit |
| `stats.rs` | 945 | /stats snapshot |
| `cd.rs` | 1,605 | Session root change |
| `mode.rs` | 485 | Mode × Autonomy policy |
| `motion.rs` | 515 | Animation policy |
| `net_guard.rs` | 506 | SSRF guard |
| `trust.rs` | 608 | Workspace trust gate |
| `env_file.rs` | 333 | .env loader |
| `env_file_verb.rs` | 315 | mn env explain |
| `completion.rs` | 297 | Shell completions |
| `components.rs` | 673 | Component inventory |
| `keys.rs` | 484 | Org API keys |
| `telemetry.rs` | 361 | Telemetry show/toggle |
| `telemetry_privacy.rs` | 251 | Consent gate |
| `open.rs` | 247 | Console deep links |
| `sandbox.rs` | 272 | Sandbox test/setup |
| `commit_msg.rs` | 218 | Git hook |
| `docs.rs` | 179 | Docs surface |
| `demo.rs` | 718 | Offline demo |
| `incognito.rs` | 448 | Zero-trace session |
| `hook_contract.rs` | 414 | mn-hook/1 |
| `local_custody.rs` | 255 | Names-only receipts |
| `oauth_vault.rs` | 317 | Per-grant custody |
| `mod.rs` | 28 | Declarations only |

## Error Envelope (output.rs)

```mermaid
graph TD
    OUT["Outcome<br/>command, text, data"] --> EMIT["output::emit()"]
    ERR["ErrorOutcome<br/>message, cause, fix, code"] --> EMITERR["output::emit_error()"]
    ERR --> ENVELOPE["ErrorEnvelope<br/>schema v1"]

    EMIT -->|json| JSON["JSON to stdout"]
    EMIT -->|human| TEXT["Text to stdout"]
    EMITERR -->|stderr| STDERR["Text to stderr"]
    ENVELOPE -->|MEMNOTH_ERROR_ENVELOPE=v1| JSONERR["JSON to stderr"]

    style OUT fill:#4caf50,color:#fff
    style ERR fill:#f44336,color:#fff
```

### ErrorCode Variants

| Code | Exit | Retryable |
|------|------|-----------|
| `Usage` | 2 | No |
| `Auth` | 3 | No |
| `NotFound` | 1 | No |
| `Transient` | 1 | Yes |
| `Unsupported` | 1 | No |
| `Conflict` | 1 | No |
| `RateLimited` | 1 | Yes |
| `Cancelled` | 1 | No |

### Converters

- `ErrorOutcome::from_anyhow(err)` — generic
- `ErrorOutcome::from_cloud(CloudError)` — control plane errors

## Trust Gate Flow

```
lib.rs::run()
    │
    ├─ needs_trust(verb)?
    │   ├─ yes → trust::check(&root, cli.trust_folder)
    │   │         ├─ trusted → pass
    │   │         └─ untrusted → fail (unless --trust-folder)
    │   └─ no → skip
    │
    └─ env_load_allowed(trust_passed)
        ├─ true → env_file::load()
        └─ false → skip .env
```

Trust store: `~/.memnoth/trust.json`, keyed by canonical path, atomic write, fail-closed parse.

## Net Guard

| Function | Purpose |
|----------|---------|
| `strip_proxy_env()` | Remove proxy vars for internal calls |
| `validate_configured_url()` | Pre-request URL check |
| `validate_provider_url()` | Provider endpoint check |
| `redirect_policy()` | Max 5 redirects |
| `classify_hosts()` | Loopback / private / public |

## Mode × Autonomy

```mermaid
graph TD
    subgraph "Mode (what you can do)"
        ASKM["Ask — questions only"]
        PLANM["Plan — planning only"]
        BUILDM["Build — full write access"]
        DEBUGM["Debug — diagnosis focus"]
        REVIEWM["Review — analysis focus"]
    end

    subgraph "Autonomy (how much asking)"
        ASKA["Ask — always confirm"]
        ACCEPT["AcceptEdits — auto-accept edits"]
        AUTO["Auto — full auto"]
    end

    ASKM --> ASKA
    PLANM --> ASKA
    BUILDM --> AUTO
    DEBUGM --> ACCEPT
    REVIEWM --> ACCEPT

    style BUILDM fill:#e91e63,color:#fff
    style AUTO fill:#ff9800,color:#fff
```

`directive(mode, autonomy)` produces the system prompt prefix.

## Receipt Schemas

| Module | Schema |
|--------|--------|
| `hook_contract.rs` | `mn-hook/1` |
| `incognito.rs` | `mn-incognito/1` |
| `local_custody.rs` | `mn-local-custody/1` |
| `oauth_vault.rs` | `mn-oauth-vault/1` |
| `telemetry_privacy.rs` | `mn-telemetry-privacy/1` |

## Test Counts

230 test attributes across 22 of 28 files.

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/platform/README.md](../../src/platform/README.md)
