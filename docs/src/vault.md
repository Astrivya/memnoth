# vault/ — Centralized Reference

Deep-dive companion to [src/vault/README.md](../../src/vault/README.md).

## Command Categories

```mermaid
graph TD
    VAULT["mn vault"] --> LIFECYCLE["Lifecycle"]
    VAULT --> TEMPORAL["Temporal queries"]
    VAULT --> BELIEFS["Beliefs"]
    VAULT --> LINKS["Links"]
    VAULT --> SEARCH["Search"]
    VAULT --> MAINT["Maintenance"]
    VAULT --> TRANSFER["Transfer"]
    VAULT --> AUDIT["Audit"]
    VAULT --> SYNC["Cloud sync"]

    LIFECYCLE --> L1["init, status, invariants, stats"]
    TEMPORAL --> T1["asof, history, contradictions, timeline, explain, graph"]
    BELIEFS --> B1["remember, propose, proposals, approve, reject, recall, forget, correct"]
    LINKS --> L2["link, unlink"]
    MAINT --> M1["gc, prune, reindex, merge, duplicates, top"]
    TRANSFER --> TR1["export, import, backup, restore"]
    SYNC --> S1["sync, sync --project, sync --team"]

    style VAULT fill:#2196f3,color:#fff
    style TEMPORAL fill:#e91e63,color:#fff
```

## Three Core Questions

| Question | Command | Engine function |
|----------|---------|-----------------|
| What was true at T? | `asof` | `vault_history` |
| How did this change? | `history` | `belief_events_where` |
| What disagrees? | `contradictions` | `belief_events_where` |

Nothing re-derives SQL. All semantics from `memnoth_engine`.

## Forget Verification Lanes

```mermaid
graph LR
    FORGET["vault forget"] --> VERIFY["verify_forget()"]
    VERIFY --> L1["Tombstone"]
    VERIFY --> L2["ByName"]
    VERIFY --> L3["EntityAt"]
    VERIFY --> L4["Current"]
    VERIFY --> L5["EntityFts"]
    VERIFY --> L6["Hybrid"]
    VERIFY --> L7["Observations"]
    L1 --> VERDICT{"Residue found?"}
    L2 --> VERDICT
    L3 --> VERDICT
    L4 --> VERDICT
    L5 --> VERDICT
    L6 --> VERDICT
    L7 --> VERDICT
    VERDICT -->|no| OK["Verified"]
    VERDICT -->|yes| RESIDUE["ResidueFound { lane }"]

    style OK fill:#4caf50,color:#fff
    style RESIDUE fill:#f44336,color:#fff
```

`ForgetVerdict::ResidueFound { lane }` names the exact lane — never a generic failure.

## Backup & Restore

```
Backup:
  vault.db → flate2::GzEncoder → vault.db.gz (magic: 1f 8b)

Restore:
  vault.db.gz → detect magic (1f 8b) → GzDecoder → vault.db
  vault.db → byte-for-byte SQLite copy (no compression)
```

Round trip tested in `tests/cli/exit_codes.rs`.

## Cache Purge

After `vault forget --purge-cache`:

```
1. Advance epoch → old entries unaddressable immediately
2. Remove + zeroize derived caches (embeddings, model responses)
3. Key: (namespace, acl, epoch, entry)
4. Local-only: no network, no server endpoint
```

| Constant | Value |
|----------|-------|
| `DEFAULT_CACHE_TTL_MS` | 5,000 |
| `REVOKED_CACHE_TTL_MS` | 0 |

## Observation Kinds

```rust
OBSERVATION_KINDS = ["fact", "decision", "lesson", "gotcha", "correction"]
```

Unknown kinds refused. Every write goes through `add_entity` / `ingest_observation_idempotent`.

## Error Pattern

```rust
Result<Outcome, ErrorOutcome>
```

`ErrorOutcome` carries:
- `ExitCode`
- `.with_cause()` — what went wrong
- `.with_fix()` — how to fix it
- `.with_docs_url()` — where to learn more

## Test Counts

24 test attributes across 4 test modules in `mod.rs` + 5 in `cache_purge.rs`.

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/vault/README.md](../../src/vault/README.md) · **Concept:** [vault_temporal.md](../concepts/vault_temporal.md)
