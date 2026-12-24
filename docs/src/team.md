# team/ — Centralized Reference

Deep-dive companion to [src/team/README.md](../../src/team/README.md).

## Two Halves

```mermaid
graph TD
    subgraph "Live commands (control plane + Coord DB)"
        MOD["mod.rs<br/>task board"]
        TEAMS["teams.rs<br/>/api/v1/teams"]
        ORG["org.rs<br/>/api/v1/org"]
    end

    subgraph "Pure policy cores"
        GRANTS["grants.rs"]
        PACK["team_pack.rs"]
        SEARCH["team_context_search.rs"]
        BUNDLES["customer_bundles.rs"]
        LICENSING["education_licensing.rs"]
        KEYINH["key_inheritance.rs"]
        FEDERATION["partner_federation.rs"]
    end

    PACK --> PACKV["team_pack_verb.rs"]

    MOD --> COORD["memnoth_coord::Coord"]
    TEAMS --> CLOUD["memnoth_cloud_client"]
    ORG --> CLOUD

    style MOD fill:#2196f3,color:#fff
    style GRANTS fill:#4caf50,color:#fff
```

## Task Board Verbs

| Verb | Action |
|------|--------|
| `team claim` | Claim a task |
| `team release` | Release a claim |
| `team tasks` | List tasks |
| `team inbox` | Check inbox |
| `team presence` | Show who's active |
| `team lock` | Acquire/release lock |
| `team handoff` | Hand off a task |
| `team review` | Review queue |
| `team audit` | Audit trail |
| `team enforce` | Enforce seat limits |

Session ID: `stable_session_id(user, home)` → `u-<name>@<hash16>`. Explicitly not authenticated.

## Grants Decision Tree

```mermaid
graph TD
    REQ["Tool request"] --> EXACT{"Exact match?"}
    EXACT -->|no| DENY["Deny: no_grant"]
    EXACT -->|yes| TIER{"Tier?"}
    TIER -->|T0 or T3| DENY2["Deny: not_grantable"]
    TIER -->|T1 or T2| EXPIRED{"Expired?"}
    EXPIRED -->|yes| DENY3["Deny: expired"]
    EXPIRED -->|no| BUDGET{"Budget left?"}
    BUDGET -->|no| DENY4["Deny: budget_exhausted"]
    BUDGET -->|yes| ALLOW["Allow + consume"]

    style ALLOW fill:#4caf50,color:#fff
    style DENY fill:#f44336,color:#fff
```

Matching: exact, case-sensitive, fail-closed.

## Context Pack

`mn-pack/1` schema. Manifest of pinned references (pointers with hashes, not copies).

| Rule | Enforcement |
|------|-------------|
| Membership never widens access | `trim_pack()` by `ViewerGrants` |
| Deny wins | `SkipReason::Denied` checked first |
| Counts reconcile | `offered == disclosed + skipped` |

Export: `mn-pack.json`, `AGENTS.md`, `PACK-INDEX.txt`

## Policy Cores

| Module | Schema | Gate | Kill reason |
|--------|--------|------|-------------|
| `education_licensing` | `mn-education-licensing/1` | ≥ 3 published pilots | Named `KillReason` |
| `key_inheritance` | `mn-key-inheritance/1` | Timer ∧ heartbeat | Timer alone never releases |
| `partner_federation` | `mn-partner-federation/1` | Signed ∧ in-scope | Revocation terminal |
| `customer_bundles` | `mn-customer-bundles/1` | `leak_check()` | Fail-closed audit |

## Team Health Metrics

| Metric | Formula |
|--------|---------|
| `pending_ratio` | pending / total |
| `blocked_ratio` | blocked / total |
| `complete_ratio` | complete / total |
| `empty_share` | tasks with no assignee |
| `ready_share` | tasks ready to start |
| `active_share` | tasks in progress |

All ratios carry denominators. `ratio_label()` for human rendering.

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/team/README.md](../../src/team/README.md)
