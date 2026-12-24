# integrations/ — Centralized Reference

Deep-dive companion to [src/integrations/README.md](../../src/integrations/README.md).

## Dependency Map

```mermaid
graph TD
    subgraph "Cloud"
        CLOUD_CLIENT["memnoth_cloud_client::CloudClient"]
        CLOUD["cloud.rs"] --> CLOUD_CLIENT
        BILLING["billing.rs"] --> CLOUD_CLIENT
        PROJECTS["projects.rs"] --> CLOUD_CLIENT
        REPORT["report.rs"] --> CLOUD_CLIENT
        FEEDBACK["feedback.rs"] --> CLOUD_CLIENT
    end

    subgraph "Local servers"
        SERVE["serve.rs<br/>HTTP + Bearer token"]
        ACP["acp.rs<br/>stateless ACP"]
    end

    subgraph "Pure cores"
        WATCHDOG["watchdog.rs"]
        PREFETCH["prefetch.rs"]
        CLOUDOPS["cloud_ops.rs"]
    end

    subgraph "Verb wiring"
        WATCHDOGV["watchdog_verb.rs"] --> WATCHDOG
        PREFETCHV["prefetch_verb.rs"] --> PREFETCH
    end

    style CLOUD_CLIENT fill:#ff9800,color:#fff
    style SERVE fill:#2196f3,color:#fff
    style WATCHDOG fill:#4caf50,color:#fff
```

## Cloud API Routes Used

| Module | Routes |
|--------|--------|
| `cloud.rs` | `GET /api/v1/me`, sync endpoints |
| `billing.rs` | `GET /api/v1/credits`, `GET /api/v1/org` |
| `projects.rs` | `GET /api/v1/projects` |
| `report.rs` | `POST /api/v1/sessions` |
| `feedback.rs` | `POST /api/v1/feedback` |

## Report Rules (report.rs)

1. Never block the screen — background thread
2. Never fail a session — errors → `~/.memnoth/report.log`
3. Never send what privacy mode withholds:
   - `metadata-only` → counts only
   - `balanced` / `open` → transcript included

## Serve Security Model

```
Request
    ├─ Route = /health? → allow
    ├─ Authorization: Bearer <token> → must match per-machine secret
    ├─ Host header → must name this machine (DNS-rebinding defense)
    └─ Non-loopback bind → explicit token required
```

## Watchdog Lifecycle

```mermaid
stateDiagram-v2
    [*] --> Proposed : tick()
    Proposed --> Accepted : human decision
    Proposed --> Dismissed : human decision
    Proposed --> Expired : age > threshold
    Accepted --> [*]
    Dismissed --> [*]
    Expired --> [*]

    note right of Proposed
        One decision only.
        Never auto-accepted.
    end note
```

| Concept | Rule |
|---------|------|
| Dedupe | Fresher evidence only (`is_duplicate_sighting`) |
| Futility | `consecutive_dismissals` + `precision_percent` → `FutilitySuggestion` |
| Age buckets | `Fresh` / `Aging` / `Stale` |

## Prefetch Invariants

| Invariant | Enforcement |
|-----------|-------------|
| Shadow only | Policy built with `shadow = true` whatever caller asks |
| Never auto-inject | `auto_inject: false`, `injectable: false` |
| Expired evidence dropped | `VerificationState::ExpiredEvidence` filtered |
| Reconciliation | `used + wasted <= predicted` (arithmetic, not assertion) |
| Zero denominators | → `None`, never 0% |

## External Import

- Heuristic field-agnostic walker
- `offered == sum of dispositions` (reconciled)
- Documents/chunks are receipts, never beliefs
- Forgotten entries skipped
- Secret-shaped content quarantined — value never reaches receipt/vault/log
- Bounded cursor pages via `crate::pagination_follower`

## Extension Format

```
<name>/
├── manifest.json
├── agents/
├── skills/
├── commands/
├── hooks/
├── mcp/
├── themes/
└── README.md
```

`extension_commands.rs`: "Nothing is executed here — the body is a prompt."

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/integrations/README.md](../../src/integrations/README.md)
