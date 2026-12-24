# session/ — Centralized Reference

Deep-dive companion to [src/session/README.md](../../src/session/README.md).

## On-Disk Layout

```
~/.memnoth/
├── sessions/
│   ├── main.jsonl              Default session transcript
│   ├── main.json               Metadata (model, modified_ms)
│   ├── main.cwd.json           Last working directory
│   ├── main.usage.json         Token counts
│   └── <name>.jsonl            Named sessions
│
├── checkpoints/
│   └── <session>/
│       ├── 0.jsonl             Checkpoint 0 transcript
│       ├── 0.json              Checkpoint 0 metadata
│       ├── 1.jsonl
│       ├── 1.json
│       └── cursor.json         Current position
│
└── goals/
    └── <session>.json          Goals and plans
```

## Session Lifecycle

```mermaid
stateDiagram-v2
    [*] --> Created : session start
    Created --> Running : first message
    Running --> Running : turn N
    Running --> Paused : /pause or idle
    Paused --> Running : /resume
    Running --> Checkpointed : /checkpoint
    Checkpointed --> Running : /undo → resume
    Running --> HandedOff : session handoff
    HandedOff --> Running : session attach
    Running --> Deleted : session delete
    Deleted --> [*]
```

## Handoff Bundle

`mn-session-handoff/1` schema:

| Field | Contents |
|-------|----------|
| `goal_state` | Current goal + plan |
| `repository_state` | Branch, dirty files, recent commits |
| `attempt_records` | What was tried |
| `verification_record` | Only checks that actually ran |
| `pending_approvals` | Awaiting human decision |

### Honesty Rules

- `strip_hidden_reasoning()` removes provider keys recursively
- `VerificationRecord` holds only executed checks, revision-stamped
- State mismatch → refusal (`ReconcileReason`), never silent overwrite

## Staged Restore Order

```
1. Refuse missing live          → refused_missing_live
2. Write <live>.stage
3. Verify FNV-1a-64 checksum    → empty expected never matches (fail closed)
4. Swap stage → live            → restored
5. Mismatch → discard stage     → refused_checksum_mismatch
```

Std-only, filesystem-free (`BTreeMap<String, Vec<u8>>`). The real filesystem path in `vault.rs::restore` mirrors this ordering.

## Startup Budget

Gates on `max` (worst sample), never a mean.

| Condition | Result |
|-----------|--------|
| Empty samples | `status: "unverified"`, `verified: false`, `passed: false` |
| Max ≤ budget | `passed: true` |
| Max > budget | `passed: false` |

Std-only, tested via external path-included test files.

## Module Path Declaration

```rust
// session_cmd.rs
#[path = "handoff_reconcile.rs"]
pub mod handoff_reconcile;
```

Keeps the handoff shape beside the verb it serves.

## Test Counts

33 test attributes across 4 of 6 files.

---

**Back:** [src/README.md](../README.md) · **Inline:** [src/session/README.md](../../src/session/README.md)
