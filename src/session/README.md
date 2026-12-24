# session/ — Named Sessions on Disk

The conversation that outlives a terminal. A session is a name + JSONL file under `~/.memnoth/sessions/`. This module owns naming and directory management; the JSONL format belongs to `memnoth-session`.

## Files

```
session/
├── mod.rs                  SessionStore, naming, listing, recording (945 lines)
├── session_cmd.rs          mn session verb implementations (1,204 lines)
├── checkpoint.rs           JSONL snapshots for /undo and /redo (366 lines)
├── handoff_reconcile.rs    Declared handoff bundles + reconciliation (525 lines)
├── staged_restore.rs       Stage → verify → swap restore core (342 lines)
└── startup_budget.rs       Startup-latency budget gate (309 lines)
```

## Architecture

```mermaid
graph TD
    subgraph "Verbs"
        START["session start"] --> STORE
        RESUME["session resume"] --> STORE
        LIST["session list"] --> STORE
        STATUS["session status"] --> STORE
        STOP["session stop"] --> STORE
        HANDOFF["session handoff"] --> RECONCILE["handoff_reconcile.rs"]
        REPLAY["session replay"] --> STORE
        ATTACH["session attach"] --> STORE
        EXEC["session exec"] --> STORE
    end

    subgraph "Storage"
        STORE["SessionStore<br/>mod.rs"]
        JSONL["JSONL transcript<br/>~/.memnoth/sessions/<name>.jsonl"]
        CWD["cwd.json<br/>last working directory"]
        USAGE["usage.json<br/>token counts"]
    end

    subgraph "Checkpoints"
        CKPT["checkpoint.rs"]
        CKPT_DIR["~/.memnoth/checkpoints/<session>/"]
        REWIND["<session>-rewind.jsonl<br/>restore target"]
    end

    subgraph "Handoff"
        RECONCILE
        MANIFEST["HandoffManifest<br/>mn-session-handoff/1"]
        REPO["RepositoryState"]
        VERIFY["VerificationRecord"]
    end

    subgraph "Restore"
        STAGED["staged_restore.rs<br/>mn-staged-restore/1"]
        STAGE["<live>.stage"]
        SWAP["atomic swap"]
    end

    subgraph "Budget"
        BUDGET["startup_budget.rs<br/>mn-startup-budget/1"]
    end

    STORE --> JSONL
    STORE --> CWD
    STORE --> USAGE
    CKPT --> JSONL
    CKPT --> CKPT_DIR
    CKPT --> REWIND
    RECONCILE --> MANIFEST
    MANIFEST --> REPO
    MANIFEST --> VERIFY

    style STORE fill:#2196f3,color:#fff
    style CKPT fill:#4caf50,color:#fff
    style RECONCILE fill:#ff9800,color:#fff
    style STAGED fill:#9c27b0,color:#fff
    style BUDGET fill:#78909c,color:#fff
```

## SessionStore

Core type in `mod.rs`. Manages the sessions directory.

| Method | Purpose |
|--------|---------|
| `new()` | Create with default session name |
| `dir()` | Sessions directory path |
| `path(name)` | JSONL file for a session |
| `load_or_create(name)` | Open existing or create new |
| `save(session)` | Write JSONL |
| `list()` | All sessions, sorted by recency |
| `recent()` | Most recent session name |
| `next_name()` | Auto-generated next session name |
| `create(name)` | Create empty session |
| `rename(old, new)` | Rename session |
| `delete(name)` | Remove session |
| `record(...)` | Append a message to the transcript |
| `save_cwd(path)` | Store last working directory |
| `load_cwd()` | Retrieve last working directory |

Constants: `SESSION_MODEL = "memnoth-local"`, `DEFAULT_SESSION = "main"`.

## Checkpoints

`checkpoint.rs` powers `/undo` and `/redo` in the TUI.

On-disk layout:

```
~/.memnoth/checkpoints/<session>/
├── 0.jsonl          checkpoint 0 transcript
├── 0.json           checkpoint 0 metadata
├── 1.jsonl          checkpoint 1 transcript
├── 1.json           checkpoint 1 metadata
└── cursor.json      current position
```

Restores go to `<session>-rewind.jsonl`, never over the live transcript.

## Handoff

`handoff_reconcile.rs` implements declared handoff bundles (`mn-session-handoff/1`):

- `capture()` — snapshot repository state, goal state, verification records
- `reconcile()` — compare declared vs actual, refuse on state mismatch
- `strip_hidden_reasoning()` — remove provider-specific keys recursively
- `VerificationRecord` — holds only checks that actually ran, revision-stamped

Honesty rules:
- No hidden reasoning in the bundle
- No invented verification — only executed checks are recorded
- State mismatch → refusal, not silent overwrite

## Staged Restore

`staged_restore.rs` implements the core restore ordering:

1. Refuse if live file missing (`refused_missing_live`)
2. Write `<live>.stage`
3. Verify FNV-1a-64 checksum (empty expected value never matches — fail closed)
4. Only then swap: stage → live
5. Mismatch → discard stage, live untouched (`refused_checksum_mismatch`)

Std-only, filesystem-free (a `BTreeMap<String, Vec<u8>>` stands in for files). The real filesystem path in `vault.rs::restore` mirrors this ordering.

## Startup Budget

`startup_budget.rs` gates on `max` (worst sample), never a mean.

- Empty samples → `status: "unverified"`, `verified: false`, `passed: false`, `null` statistics
- Std-only, defines its own `Value`/`Result`/`Error` types
- Tested via external path-included test files

## Module Path Declaration

`session_cmd.rs` declares `handoff_reconcile.rs` via `#[path]`:

```rust
#[path = "handoff_reconcile.rs"]
pub mod handoff_reconcile;
```

This keeps the handoff shape beside the verb it serves and reachable as `memnoth::session_cmd::handoff_reconcile`.

---

**See also:** [docs/src/session.md](../../docs/src/session.md) for the centralized deep-dive.
