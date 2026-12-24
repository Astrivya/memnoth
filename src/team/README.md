# team/ — Team/Org Coordination & Policy Cores

Two halves: live commands over the coordination DB and control plane, plus pure schema-tagged policy cores.

## Files

```
team/
├── mod.rs                  Local shared task board (claim, release, tasks, inbox, …) (810 lines)
├── teams.rs                Org teams via control plane (2,749 lines)
├── org.rs                  Tenant surface: members, invites, SSO (1,160 lines)
├── grants.rs               Remembered approvals: exact-tool grants (2,100 lines)
│
├── team_pack.rs            Context-pack manifest core (2,354 lines)
├── team_pack_verb.rs       Build/preview/apply wiring (286 lines)
├── team_context_search.rs  Team-scoped search with deny prefix (300 lines)
│
├── customer_bundles.rs     Enterprise bundle leak check (170 lines)
├── education_licensing.rs  Pilot gate: 3 published pilots (464 lines)
├── key_inheritance.rs      Dead-man switch (199 lines)
└── partner_federation.rs   Partner admission + revocation (203 lines)
```

## Architecture

```mermaid
graph TD
    subgraph "Live commands (control plane)"
        MOD["mod.rs<br/>task board (Coord SQLite)"]
        TEAMS["teams.rs<br/>/api/v1/teams"]
        ORG["org.rs<br/>/api/v1/org, members, invites"]
    end

    subgraph "Pure policy cores"
        GRANTS["grants.rs<br/>exact-tool grants"]
        PACK["team_pack.rs<br/>mn-pack/1"]
        SEARCH["team_context_search.rs<br/>mn-team-context-search/1"]
        BUNDLES["customer_bundles.rs<br/>mn-customer-bundles/1"]
        LICENSING["education_licensing.rs<br/>mn-education-licensing/1"]
        KEYINH["key_inheritance.rs<br/>mn-key-inheritance/1"]
        FEDERATION["partner_federation.rs<br/>mn-partner-federation/1"]
    end

    PACK --> PACKV["team_pack_verb.rs<br/>build / preview / apply"]
    MOD --> COORD["memnoth_coord::Coord"]
    TEAMS --> CLOUD["memnoth_cloud_client"]
    ORG --> CLOUD

    style MOD fill:#2196f3,color:#fff
    style GRANTS fill:#4caf50,color:#fff
    style PACK fill:#4caf50,color:#fff
```

## Task Board (mod.rs)

Backed by `memnoth_coord::Coord` SQLite at `ctx.coord_path()`. Verbs: `claim`, `release`, `tasks`, `inbox`, `presence`, `lock`, `handoff`, `review`, `audit`, `enforce_seat`, `enforce`, `team_namespace`, `team_provenance`, `team_disputed`.

`stable_session_id(user, home)` → FNV-style hash → `u-<name>@<hash16>`. Explicitly *not* an authenticated identity.

## Grants (Pure Core)

- Exact-tool grants with expiry/revocation
- Matching is exact and case-sensitive, fail-closed
- `T0`/`T3` are never grantable, only `T1`/`T2`
- `PromptBudget` with `check_budget()` and `try_consume()`
- Mirrors `crate::policy_decide::Tier` variant-for-variant

## Context Pack (team_pack.rs)

A versioned manifest of pinned references (rules/skills/decisions/connections) — pointers with hashes, not copies.

Rules:
- Membership never widens access
- Deny wins
- `offered == disclosed + skipped` always

Export files: `mn-pack.json`, `AGENTS.md`, `PACK-INDEX.txt`

## Notable Policy Cores

| Module | Gate | Rule |
|--------|------|------|
| `education_licensing` | ≥ 3 published pilots | `KillReason` named on failure |
| `key_inheritance` | Timer + heartbeat conjunction | Timer alone never releases |
| `partner_federation` | Signed + in-scope | Revocation is terminal |
| `customer_bundles` | `leak_check()` | Fail-closed audit |

---

**See also:** [docs/src/team.md](../../docs/src/team.md)
