# vault/ — Temporal Vault CLI Surface

The temporal vault through the engine's own semantics. Nothing re-derives SQL — history and contradiction queries come from `memnoth_engine`. Every write goes through `add_entity` / `ingest_observation_idempotent`.

## Files

```
vault/
├── mod.rs          All mn vault verbs (~5,850 lines)
├── affected.rs     Commits and chats that mention a belief while an old version stood
└── cache_purge.rs  Local derived-cache purge after revocation (370 lines)
```

## Commands

| Category | Commands |
|----------|----------|
| **Lifecycle** | `init`, `status`, `invariants`, `stats` |
| **Temporal queries** | `asof`, `history`, `contradictions`, `affected`, `timeline`, `explain`, `graph` |
| **Beliefs** | `remember`, `propose`, `proposals`, `approve`, `reject`, `recall`, `forget`, `correct` |
| **Links** | `link`, `unlink` |
| **Search** | `search` |
| **Maintenance** | `gc`, `prune`, `reindex`, `merge`, `duplicates`, `top` |
| **Transfer** | `export`, `import`, `backup`, `restore` |
| **Audit** | `audit` |
| **Cloud sync** | `sync [--project ID \| --team ID] [--dry-run]` (reports active org and resolved scope; org-wide default hints at `mn projects use`) |

## Architecture

```mermaid
graph TD
    subgraph "CLI verbs"
        VERBS["mod.rs<br/>38 command functions"]
    end

    subgraph "Engine"
        ENGINE["memnoth_engine::MemoryEngine"]
        HISTORY["vault_history"]
        EVENTS["belief_events_where"]
        TIMELINE["vault_timeline"]
    end

    subgraph "Cache"
        PURGE["cache_purge.rs<br/>epoch-keyed derived cache"]
    end

    VERBS --> ENGINE
    VERBS --> HISTORY
    VERBS --> EVENTS
    VERBS --> TIMELINE
    VERBS --> PURGE

    ENGINE --> SQLITE[("SQLite<br/>~/.memnoth/vault.db")]

    style VERBS fill:#2196f3,color:#fff
    style ENGINE fill:#e91e63,color:#fff
    style PURGE fill:#ff9800,color:#fff
```

## Three Core Questions

1. **`asof`** — What was true at time T?
2. **`history`** — How did this belief change?
3. **`contradictions`** — What beliefs disagree?

All answered by the engine, not re-implemented here.

## Forget Verification

```rust
enum ForgetLane { Tombstone, ByName, EntityAt, Current, EntityFts, Hybrid, Observations }
enum ForgetVerdict { Verified, ResidueFound { lane }, NoRecord }
```

`verify_forget()` probes each lane. `ResidueFound` names the lane where residue was found — never a generic failure.

## Backup & Restore

Gzip compression via `flate2`:

- **Backup**: `flate2::write::GzEncoder` writes a real gzip stream
- **Restore**: Detects magic bytes (`1f 8b`), reads with `GzDecoder`
- Plain backup stays a byte-for-byte SQLite copy
- Round trip tested in `tests/cli/exit_codes.rs`

## Cache Purge

After `vault forget --purge-cache` revokes an entity:

1. Advance epoch → old entries become unaddressable immediately
2. Remove + zeroize derived caches (embeddings, model responses)
3. Key: `(namespace, acl, epoch, entry)`
4. Explicitly local-only: no network, no server endpoint

Constants: `DEFAULT_CACHE_TTL_MS = 5000`, `REVOKED_CACHE_TTL_MS = 0`.

## Observation Kinds

```rust
OBSERVATION_KINDS = ["fact", "decision", "lesson", "gotcha", "correction"]
```

Unknown kinds are refused.

## Error Pattern

Standard CLI error envelope:

```rust
Result<Outcome, ErrorOutcome>
```

`ErrorOutcome` carries `ExitCode`, `.with_cause()`, `.with_fix()`, `.with_docs_url()`.

---

**See also:** [docs/src/vault.md](../../docs/src/vault.md) · [docs/concepts/vault_temporal.md](../../docs/concepts/vault_temporal.md) · [docs/concepts/backup_architecture.md](../../docs/concepts/backup_architecture.md)
