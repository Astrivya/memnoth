# Encrypted Sync

Scoped snapshots, key derivation, and domain separation.

## Architecture

```mermaid
graph TD
    subgraph "Client"
        VAULT["vault.db"] --> SNAPSHOT["Snapshot<br/>4 MiB chunks"]
        SNAPSHOT --> ENCRYPT["encrypt()<br/>XChaCha20-Poly1305"]
        ENCRYPT --> MANIFEST["Manifest<br/>BLAKE3 content hash"]
    end

    subgraph "Server"
        OBJECTS["Content-addressed objects"]
        MANIFESTS["Manifest index"]
    end

    MANIFEST --> UPLOAD["PUT /sync/manifest"]
    ENCRYPT --> PUTOBJ["PUT /sync/object/<hash>"]
    UPLOAD --> MANIFESTS
    PUTOBJ --> OBJECTS

    subgraph "Key derivation"
        PHRASE["Recovery phrase"] --> NORMALISE["Normalise"]
        NORMALISE --> ARGON2["Argon2id<br/>M=19MiB, T=2, P=1"]
        ARGON2 --> KEY["XChaCha20 key (32 bytes)"]
        SALT["Domain-separated salt"] --> ARGON2
    end

    style ENCRYPT fill:#e91e63,color:#fff
    style ARGON2 fill:#9c27b0,color:#fff
```

## Scopes

| Scope | Directory | Salt derivation | Selection |
|-------|-----------|-----------------|-----------|
| Org | `~/.memnoth/sync/` | `sync_scope_salt("org")` | Default |
| Project | `~/.memnoth/sync/scopes/project/<id>/` | `project_graph_salt(id)` | `--project <id>` |
| Team | `~/.memnoth/sync/scopes/team/<id>/` | `sync_scope_salt("team", id)` | `--team <id>` |

Domain-separated salts ensure keys are never shared across scopes.

## Crypto Parameters

| Parameter | Value |
|-----------|-------|
| KDF | Argon2id |
| Memory | 19 MiB (`ARGON2_M_COST_KIB = 19 * 1024`) |
| Iterations | 2 (`ARGON2_T`) |
| Parallelism | 1 (`ARGON2_P`) |
| Cipher | XChaCha20-Poly1305 |
| Nonce | 24 bytes |
| Key | 32 bytes |
| Salt | 16 bytes |

Server sees only `nonce || ciphertext || tag` addressed by BLAKE3 digest.

## Sync Flow

```mermaid
sequenceDiagram
    participant C as Client
    participant S as Server

    C->>C: Snapshot vault.db (4 MiB chunks)
    C->>C: encrypt(chunk) for each
    C->>C: Compute BLAKE3 hashes
    C->>S: PUT /sync/manifest (encrypted)
    C->>S: PUT /sync/object/<hash> (encrypted)
    S-->>C: Ack

    Note over C,S: Pull phase
    S-->>C: GET /sync/manifests?since=<rev>
    C->>S: GET /sync/object/<hash> (missing)
    C->>C: decrypt + verify
    C->>C: Apply: temp file → verify SQLite → swap
    C->>C: Keep .pre-sync safety copy
```

## Resume Support

State files enable resume after interruption:

| File | Contents |
|------|----------|
| `state.json` | Current sync position |
| `pending.object` | Partial object upload |
| `pending.manifest` | Partial manifest upload |

## Event Sync (ALG18)

Alternative sync model for concurrent editing:

| Concept | Rule |
|---------|------|
| Unit | Immutable append-only `Event` with BLAKE3 id |
| Snapshots | Derived by `replay()` |
| Sets/counters | CRDTs (convergent) |
| Beliefs | **Not** CRDTs — disagreements → `ReviewItem` |
| Ordering | `VectorClock { ticks: BTreeMap<ReplicaId, u64> }` |

## Conflict Rules

1. No last-write-wins
2. Merge by event id
3. Keep both corrections
4. Order by `[from, to)` validity
5. `ConflictReason`: `DivergentText`, `OverlappingValidity`, `Concurrent`, `MissingEvent`
6. Explicit `ReviewDecision` required

## PlaintextCache

Epoch-keyed cache for decrypted data:

| Event | Effect |
|-------|--------|
| Normal | Entries cached |
| Revocation | Epoch advances → old entries dropped/zeroized |
| Unknown epoch | Fail closed (`CacheError`) |

## Privacy Modes

| Mode | What's sent |
|------|-------------|
| `MetadataOnly` | Counts only |
| `Balanced` | Counts + transcript |
| `Full` | Everything |

## Related

- [../src/sync.md](../src/sync.md) — sync reference
- [../src/sync/README.md](../../src/sync/README.md) — inline docs
