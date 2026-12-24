# Vault Temporal Model

Bi-temporal beliefs, contradictions, and as-of queries.

## Core Concepts

```mermaid
graph TD
    subgraph "Bi-temporal"
        VALID["Valid time<br/>(when it was true)"]
        TRANSACTION["Transaction time<br/>(when we learned it)"]
    end

    subgraph "Belief lifecycle"
        OBSERVED["Observed"] --> RECORDED["Recorded"]
        RECORDED --> SUPERSEDED["Superseded"]
        RECORDED --> REVOKED["Revoked"]
        SUPERSEDED --> CURRENT["Current"]
    end

    subgraph "Queries"
        ASOF["asof(T)<br/>What was true at T?"]
        HISTORY["history()<br/>How did it change?"]
        CONTRADICTIONS["contradictions()<br/>What disagrees?"]
    end

    VALID --> ASOF
    TRANSACTION --> HISTORY
    RECORDED --> CONTRADICTIONS

    style VALID fill:#2196f3,color:#fff
    style TRANSACTION fill:#e91e63,color:#fff
```

## Three Core Questions

| Question | Command | Engine function |
|----------|---------|-----------------|
| What was true at time T? | `mn vault asof` | `vault_history` |
| How did this belief change? | `mn vault history` | `belief_events_where` |
| What beliefs disagree? | `mn vault contradictions` | `belief_events_where` |

Nothing re-derives SQL. All semantics from `memnoth_engine`.

## Belief Events

```rust
enum BeliefEventKind {
    Observed,      // First sighting
    Superseded,    // Replaced by newer belief
    Revoked,       // Explicitly withdrawn
    Corrected,     // Fixed (supersede + new)
}
```

Each event carries:
- `entity_id` — what it's about
- `valid_from` / `valid_to` — when it was true
- `recorded_at` — when we learned it
- `source` — where it came from

## Observation Kinds

```rust
OBSERVATION_KINDS = ["fact", "decision", "lesson", "gotcha", "correction"]
```

Unknown kinds are refused. Every write goes through `add_entity` / `ingest_observation_idempotent`.

## Contradiction Detection

```mermaid
graph TD
    BELIEF1["Belief A<br/>valid [t1, t2)"] --> OVERLAP{"Overlaps<br/>Belief B?"}
    BELIEF2["Belief B<br/>valid [t3, t4)"] --> OVERLAP
    OVERLAP -->|yes, different content| CONTRADICTION["Contradiction<br/>surfaced in report"]
    OVERLAP -->|no| OK["No conflict"]

    style CONTRADICTION fill:#f44336,color:#fff
```

`mn vault contradictions` lists all overlapping beliefs with different content.

## As-Of Query

```
mn vault asof "2026-01-15"
    │
    ├─ Filter: valid_from ≤ T < valid_to
    ├─ Filter: recorded_at ≤ T (we knew it by then)
    └─ Return: current beliefs at time T
```

## Forget & Tombstones

```
mn vault forget <entity>
    │
    ├─ Creates tombstone (not deletion)
    ├─ Verify: probe 7 lanes for residue
    │   Tombstone, ByName, EntityAt, Current,
    │   EntityFts, Hybrid, Observations
    └─ ForgetVerdict::{Verified, ResidueFound{lane}, NoRecord}
```

Tombstones are permanent. Verification is explicit.

## Cache Purge

After `forget --purge-cache`:

1. Advance epoch → old entries unaddressable
2. Remove + zeroize derived caches
3. Key: `(namespace, acl, epoch, entry)`

Local-only. No network.

## Engine Types

| Type | Purpose |
|------|---------|
| `MemoryEngine` | Main vault interface |
| `Entity` | A thing with beliefs |
| `BeliefEvent` | Temporal fact |
| `Relation` | Link between entities |
| `EntityKind` | Type classification |

## Related

- [../src/vault.md](../src/vault.md) — vault reference
- [../src/vault/README.md](../../src/vault/README.md) — inline docs
