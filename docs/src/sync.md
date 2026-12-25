# sync/ — Centralized Reference

Deep-dive companion to [src/sync/README.md](../../src/sync/README.md).

## Three Layers

```mermaid
graph TD
    subgraph "Layer 1: Transport / crypto"
        ENGINE["sync_engine.rs<br/>push / pull / apply"]
        CRYPTO["sync_crypto.rs<br/>Argon2id + XChaCha20"]
    end

    subgraph "Layer 2: Pure merge cores"
        EVENT["event_sync.rs<br/>vector clocks, replay"]
        CONFLICT["sync_conflicts.rs<br/>merge-by-event-id"]
    end

    subgraph "Layer 3: CLI / queue"
        MOD["mod.rs<br/>queue, privacy, dashboard"]
        CONFLICTV["sync_conflicts_verb.rs<br/>mn-sync-conflicts/1"]
    end

    MOD --> ENGINE
    ENGINE --> CRYPTO
    EVENT --> CONFLICT
    CONFLICT --> CONFLICTV

    style ENGINE fill:#2196f3,color:#fff
    style CRYPTO fill:#e91e63,color:#fff
    style EVENT fill:#4caf50,color:#fff
```

## Crypto Pipeline

```
recovery phrase
    → normalise
    → Argon2id (M=19MiB, T=2, P=1)
    → XChaCha20-Poly1305 key (32 bytes)
    → encrypt(vault_bytes)
    → nonce(24) || ciphertext || tag(16)
    → BLAKE3 content hash → address
```

| Constant | Value |
|----------|-------|
| `SALT_BYTES` | 16 |
| `NONCE_BYTES` | 24 |
| `KEY_BYTES` | 32 |
| `ARGON2_M_COST_KIB` | 19 × 1024 |
| `ARGON2_T` | 2 |
| `ARGON2_P` | 1 |

Server sees only `nonce || ciphertext || tag`. Canonical manifest serialisation so two devices hash the same state. Key material in `Zeroizing` buffers.

## Sync Scopes

| Scope | Directory | Salt | Selection |
|-------|-----------|------|-----------|
| Org | `~/.memnoth/sync/` | `sync_scope_salt("org")` | Default |
| Project | `~/.memnoth/sync/scopes/project/<id>/` | `project_graph_salt(id)` | `--project <id>` |
| Team | `~/.memnoth/sync/scopes/team/<id>/` | `sync_scope_salt("team", id)` | `--team <id>` |

Domain-separated salts. Mutually exclusive flags.

## Sync Engine Flow

```mermaid
graph LR
    VAULT["vault.db"] --> SNAP["Snapshot<br/>4 MiB chunks"]
    SNAP --> ENCRYPT["encrypt()"]
    ENCRYPT --> UPLOAD["Content-addressed upload"]
    UPLOAD --> PULL["Pull remote changes"]
    PULL --> VERIFY["Verify checksum"]
    VERIFY --> APPLY["Apply: temp file → verify SQLite → swap"]
    APPLY --> SAFETY[".pre-sync safety copy"]

    style ENCRYPT fill:#e91e63,color:#fff
    style APPLY fill:#4caf50,color:#fff
```

State files: `state.json`, `pending.object`, `pending.manifest` (for resume).

## Event Sync (ALG18)

| Concept | Rule |
|---------|------|
| Unit | Immutable append-only `Event` with BLAKE3 id |
| Snapshots | Derived by `replay()` |
| Sets/counters | CRDTs |
| Beliefs | **Not** CRDTs — disagreements → `ReviewItem` |
| Ordering | `VectorClock { ticks: BTreeMap<ReplicaId, u64> }` |

## Conflict Rules

1. No last-write-wins
2. Merge by event id
3. Keep both corrections
4. Order by `[from, to)` validity
5. `ConflictReason`: `DivergentText`, `OverlappingValidity`, `Concurrent`, `MissingEvent`
6. Explicit `ReviewDecision` required before single `current` value

## Privacy Modes

| Mode | Sent |
|------|------|
| `MetadataOnly` | Counts only |
| `Balanced` | Counts + transcript |
| `Full` | Everything |

## Queue Bounds

| Constant | Value |
|----------|-------|
| `MAX_QUEUE_SIZE_MB` | 100 |
| `MAX_QUEUE_ENTRIES` | 10,000 |

Exponential backoff: `backoff_delay(attempt)` (2s, 4s, 8s for the three inline
retries; retryable upload errors are 5xx, 429 and network failures). After the
retry budget or a non-retryable error, the session stays queued with its
`attempts`/`last_error` history and `mn cloud sync` reports the pending upload
and returns.

## PlaintextCache

Epoch-keyed. Revocation advances epoch → old entries dropped/zeroized. Unknown epochs fail closed (`CacheError`).

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/sync/README.md](../../src/sync/README.md) · **Concept:** [encrypted_sync.md](../concepts/encrypted_sync.md)
