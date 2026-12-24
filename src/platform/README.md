# platform/ — CLI Command Implementations

The verb layer: each file implements one or more `mn` subcommands. Also hosts cross-cutting concerns — output contract, trust gate, network guard, mode/autonomy policy.

## Files

```
platform/
├── mod.rs                Module declarations only (28 pub mod, no re-exports)
│
├── output.rs             Outcome, ExitCode, ErrorCode, ErrorEnvelope (1,139 lines)
├── auth.rs               Device flow login/logout/whoami (1,538 lines)
├── doctor.rs             Environment diagnostics, support bundle (2,221 lines)
├── update_cmd.rs         Self-update, install, uninstall (1,926 lines)
├── config_cmd.rs         config get/set/list/edit (1,204 lines)
├── stats.rs              /stats snapshot: vault, graph, MCP activity (945 lines)
├── cd.rs                 /cd session root change (1,605 lines)
├── mode.rs               Mode × Autonomy policy (485 lines)
├── motion.rs             Animation/feedback policy (515 lines)
├── net_guard.rs          Outbound URL policy, SSRF guard (506 lines)
├── trust.rs              Workspace trust gate (608 lines)
├── env_file.rs           .env loader (333 lines)
├── env_file_verb.rs      mn env explain (315 lines)
├── completion.rs         Shell completions (297 lines)
├── components.rs         Installed component inventory (673 lines)
├── keys.rs               Org API keys (484 lines)
├── telemetry.rs          Telemetry show/toggle (361 lines)
├── telemetry_privacy.rs  Consent gate, path redaction (251 lines)
├── open.rs               Cloud-console deep links (247 lines)
├── sandbox.rs            mn sandbox test/setup (272 lines)
├── commit_msg.rs         Git hook: strip AI attribution (218 lines)
├── docs.rs               mn docs surface rendering (179 lines)
├── demo.rs               Offline demo scenario (718 lines)
├── incognito.rs          Zero-trace session (448 lines)
├── hook_contract.rs      mn-hook/1 hardened hooks (414 lines)
├── local_custody.rs      Names-only receipts (255 lines)
└── oauth_vault.rs        Per-grant custody, SHA-256 only (317 lines)
```

## Architecture

```mermaid
graph TD
    subgraph "Entry"
        LIB["lib.rs<br/>run()"]
        DISPATCH["commands.rs<br/>execute()"]
    end

    DISPATCH --> OUTPUT["output.rs<br/>Outcome / ErrorOutcome"]
    DISPATCH --> AUTH["auth.rs"]
    DISPATCH --> DOCTOR["doctor.rs"]
    DISPATCH --> UPDATE["update_cmd.rs"]
    DISPATCH --> CONFIG["config_cmd.rs"]
    DISPATCH --> STATS["stats.rs"]
    DISPATCH --> CD["cd.rs"]
    DISPATCH --> MODE["mode.rs"]
    DISPATCH --> KEYS["keys.rs"]
    DISPATCH --> TELEMETRY["telemetry.rs"]
    DISPATCH --> SANDBOX["sandbox.rs"]
    DISPATCH --> COMPLETION["completion.rs"]

    subgraph "Cross-cutting"
        OUTPUT
        TRUST["trust.rs<br/>workspace trust gate"]
        NETGUARD["net_guard.rs<br/>SSRF guard"]
        ENVFILE["env_file.rs<br/>.env loader"]
        MOTION["motion.rs<br/>animation policy"]
    end

    AUTH --> TRUST
    DOCTOR --> NETGUARD
    LIB --> ENVFILE

    style OUTPUT fill:#f44336,color:#fff
    style TRUST fill:#ff9800,color:#fff
    style NETGUARD fill:#ff9800,color:#fff
```

## Standard Verb Signature

```rust
pub fn run(ctx: &AppContext, args: &XxxArgs) -> Result<Outcome>
```

Some verbs return `Result<Outcome, ErrorOutcome>` for explicit error paths.

## output.rs — The Error Backbone

| Type | Role |
|------|------|
| `Outcome` | Success carrier: `command`, `text`, `data` (JSON) |
| `ErrorOutcome` | Failure carrier: message, cause, fix, error code |
| `ExitCode` | Process exit code wrapper |
| `ErrorCode` | Enumerated error codes with `as_str()`, `exit_code()`, `retryable()` |
| `ErrorEnvelope` | JSON error body (schema v1) |

Constructors: `ErrorOutcome::usage()`, `auth()`, `not_found()`, `transient()`, `unsupported()`, `conflict()`, `rate_limited()`, `cancelled()`.

Converters: `from_anyhow()`, `from_cloud(CloudError)`.

## Cross-Cutting Concerns

### Trust Gate (`trust.rs`)

Every project read passes through `trust.rs`. Store: `~/.memnoth/trust.json`, keyed by canonical path, atomic write, fail-closed parse. Home/root/network-share are session-only by construction. `--trust-folder` never persists.

### Network Guard (`net_guard.rs`)

The one place a remote endpoint is judged. Validates configured URLs before any request, enforces max 5 redirects, classifies hosts (loopback, private, public). `strip_proxy_env()` removes proxy variables for internal calls.

### Mode × Autonomy (`mode.rs`)

Two orthogonal axes:

| Axis | Values | Defined by |
|------|--------|------------|
| `Mode` | Ask, Plan, Build, Debug, Review | Each mode's refusal |
| `Autonomy` | Ask, AcceptEdits, Auto | Write permission level |

`directive(mode, autonomy)` produces the system prompt prefix.

### Environment Layering (`env_file.rs`, `env_file_verb.rs`)

Strict precedence: real env wins over `.env`. Nothing printed. Malformed lines skipped. 64 KiB bound. Loaded once after trust. Denylisted keys refused (home/cloud/update roots, minisign keys, API key, `HOME`, `*_PROXY`).

## Receipt Pattern

Several modules carry `SCHEMA` string constants for versioned receipts:

| Module | Schema |
|--------|--------|
| `hook_contract.rs` | `mn-hook/1` |
| `incognito.rs` | `mn-incognito/1` |
| `local_custody.rs` | `mn-local-custody/1` |
| `oauth_vault.rs` | `mn-oauth-vault/1` |
| `telemetry_privacy.rs` | `mn-telemetry-privacy/1` |

## Values Never Reach Output

`env_file*`, `local_custody`, `oauth_vault`, `telemetry_privacy`, and `keys` all enforce names-only or redacted output. Secrets are printed once at creation, never re-printed.

---

**See also:** [docs/src/platform.md](../../docs/src/platform.md) for the centralized deep-dive.
