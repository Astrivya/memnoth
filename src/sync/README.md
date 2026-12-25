# sync/ — Sync, Privacy, Conflict Resolution

Three layers: transport/crypto (ciphertext only), pure merge cores (no I/O), CLI/queue wiring.

## Files

```
sync/
├── mod.rs                  Sync surface: queue, privacy, dashboard sync (1,790 lines)
├── sync_engine.rs          Encrypted vault sync: push/pull/apply (1,818 lines)
├── sync_crypto.rs          Client-side crypto: Argon2id + XChaCha20 (1,264 lines)
├── event_sync.rs           Pure event-sourced sync (ALG18) (648 lines)
├── sync_conflicts.rs       Pure conflict layer (ALG18) (811 lines)
└── sync_conflicts_verb.rs  CLI wiring: merge decision receipt (271 lines)
```

## Architecture

```mermaid
graph TD
    subgraph "Transport / crypto"
        ENGINE["sync_engine.rs<br/>push/pull/apply"]
        CRYPTO["sync_crypto.rs<br/>Argon2id + XChaCha20"]
    end

    subgraph "Pure merge cores"
        EVENT["event_sync.rs<br/>vector clocks, replay"]
        CONFLICT["sync_conflicts.rs<br/>merge-by-event-id"]
    end

    subgraph "CLI wiring"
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
    style CONFLICT fill:#4caf50,color:#fff
```

## Sync Scopes

| Scope | Path | Selection |
|-------|------|-----------|
| Org (legacy) | `~/.memnoth/sync/` | Default (no flags) |
| Project | `~/.memnoth/sync/scopes/project/<id>/` | `--project <id>` |
| Team | `~/.memnoth/sync/scopes/team/<id>/` | `--team <id>` |

Domain-separated key salts per scope. Mutually exclusive flags.

## Crypto

```
recovery phrase → normalise → Argon2id (M=19MiB, T=2, P=1) → XChaCha20-Poly1305 key
```

Server sees only `nonce || ciphertext || tag` addressed by BLAKE3 digest. Canonical manifest serialisation so two devices hash the same state. Key material in `Zeroizing` buffers.

Epoch-keyed `PlaintextCache`: revocation advances an epoch, dropping/zeroizing plaintext. Unknown epochs fail closed.

## Event Sync (ALG18)

- Travelling unit is an immutable append-only `Event` with deterministic BLAKE3 id
- Snapshots derived by `replay()`
- Sets/counters are CRDTs; **beliefs are not** — disagreements surface a `ReviewItem`, never last-write-wins
- Vector clocks for ordering

## Conflict Rules

- No last-write-wins
- Merge by event id
- Keep both corrections
- Order by `[from, to)` validity
- Surface `ConflictReason`: `DivergentText`, `OverlappingValidity`, `Concurrent`, `MissingEvent`
- Require explicit `ReviewDecision` before a single `current` value exists

## Sync Queue

Bounded: `MAX_QUEUE_SIZE_MB = 100`, `MAX_QUEUE_ENTRIES = 10000`. `mn cloud sync` retries retryable upload errors (5xx, 429, network) at most `MAX_SYNC_RETRIES = 3` times with `backoff_delay(attempt)` (2s, 4s, 8s), printing each retry to stderr; after the budget the session stays queued with its attempt history and the command reports the pending upload instead of looping.

## Privacy Modes

| Mode | What's sent |
|------|-------------|
| `MetadataOnly` | Counts only |
| `Balanced` | Counts + transcript |
| `Full` | Everything |

---

**See also:** [docs/src/sync.md](../../docs/src/sync.md) · [docs/concepts/encrypted_sync.md](../../docs/concepts/encrypted_sync.md)
