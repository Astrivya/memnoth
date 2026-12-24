# integrations/ — External Surfaces

Everything that talks to the outside: cloud control plane, local network servers, filesystem observation loops, provider credentials, extensions, external import.

## Files

```
integrations/
├── mod.rs                      Module declarations (18 pub mod)
│
├── cloud.rs                    Cloud sync, profile, billing (248 lines)
├── billing.rs                  mn invoices, plan, limits (358 lines)
├── projects.rs                 mn projects — org project inventory (795 lines)
├── report.rs                   Session reporting to control plane (1,300 lines)
├── feedback.rs                 Two front ends, one POST (1,415 lines)
├── cloud_ops.rs                Capacity/cost from measured counters (260 lines)
│
├── serve.rs                    Local HTTP API for editors (749 lines)
├── acp.rs                      Stateless Agent Communication Protocol (229 lines)
│
├── connect.rs                  Provider API key configuration (2,564 lines)
├── extension.rs                Extension format: new/list/uninstall/doctor (1,391 lines)
├── extension_commands.rs       /ext:<name> resolution (236 lines)
├── external_import.rs          Import external memory as proposals (2,257 lines)
│
├── watchdog.rs                 Propose-only watchdog core (1,848 lines)
├── watchdog_verb.rs            mn watchdog receipt (238 lines)
├── prefetch.rs                 Predictive context prefetch core (1,342 lines)
├── prefetch_verb.rs            mn prefetch shadow-only wiring (221 lines)
├── watch.rs                    Incremental graph indexing on file changes (733 lines)
│
└── budget.rs                   What the next request may spend (172 lines)
```

## Architecture

```mermaid
graph TD
    subgraph "Cloud verbs"
        CLOUD["cloud.rs"] --> CLIENT["memnoth_cloud_client"]
        BILLING["billing.rs"] --> CLIENT
        PROJECTS["projects.rs"] --> CLIENT
        REPORT["report.rs"] --> CLIENT
        FEEDBACK["feedback.rs"] --> CLIENT
    end

    subgraph "Local servers"
        SERVE["serve.rs<br/>HTTP API"]
        ACP["acp.rs<br/>ACP protocol"]
    end

    subgraph "Provider / extensions"
        CONNECT["connect.rs<br/>API keys"]
        EXT["extension.rs<br/>extension format"]
        EXT_CMD["extension_commands.rs"]
        IMPORT["external_import.rs<br/>memory import"]
    end

    subgraph "Observation loops"
        WATCHDOG["watchdog.rs<br/>pure core"]
        WATCHDOGV["watchdog_verb.rs"]
        PREFETCH["prefetch.rs<br/>pure core"]
        PREFETCHV["prefetch_verb.rs"]
        WATCH["watch.rs<br/>file watcher"]
    end

    BUDGET["budget.rs"]

    style CLIENT fill:#ff9800,color:#fff
    style SERVE fill:#2196f3,color:#fff
    style WATCHDOG fill:#4caf50,color:#fff
    style PREFETCH fill:#4caf50,color:#fff
```

## Three Tiers

| Tier | Modules | Returns |
|------|---------|---------|
| Cloud verbs | `cloud`, `billing`, `projects`, `report`, `feedback` | `Result<Outcome, ErrorOutcome>` |
| Pure cores | `watchdog`, `prefetch`, `cloud_ops` | `serde_json::Result<Value>` |
| Verb wiring | `watchdog_verb`, `prefetch_verb` | Re-exports core types |

## Security Model

- **serve.rs**: Every route except `/health` needs `Authorization: Bearer <token>`; `Host` must name this machine (DNS-rebinding defense); non-loopback bind requires explicit token
- **acp.rs**: Stateless, one turn per connection, no initialize handshake
- **connect.rs**: Keys stored via `memnoth-auth` credential store (OS keychain + file fallback)
- **external_import.rs**: Secret-shaped content quarantined without its value ever reaching receipt/vault/log

## Propose-Only Patterns

Both `watchdog` and `prefetch` are deliberately non-acting:

- **watchdog**: `WatchProposal` is data, not an action. The verb never accepts/dismisses/executes. Every packet stays `proposed`.
- **prefetch**: Policy built with `shadow = true` whatever the caller asks. `auto_inject: false`, `injectable: false`, empty `served_pieces`.

---

**See also:** [docs/src/integrations.md](../../docs/src/integrations.md)
