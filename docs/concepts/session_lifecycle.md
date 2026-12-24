# Session Lifecycle

How sessions start, run, pause, checkpoint, hand off, and end.

## State Machine

```mermaid
stateDiagram-v2
    [*] --> Created : session start
    Created --> Running : first message
    Running --> Running : turn N
    Running --> Paused : idle / pause
    Paused --> Running : resume
    Running --> Checkpointed : /checkpoint
    Checkpointed --> Running : /undo → resume
    Running --> HandedOff : session handoff
    HandedOff --> Running : session attach
    Running --> Deleted : session delete
    Deleted --> [*]

    note right of Running
        JSONL transcript at
        ~/.memnoth/sessions/<name>.jsonl
    end note
```

## Session Storage

```
~/.memnoth/sessions/
├── main.jsonl          Transcript (JSON Lines)
├── main.json           Metadata { model, modified_ms }
├── main.cwd.json       Last working directory
├── main.usage.json     Token counts
├── <name>.jsonl        Named sessions
└── <name>.json
```

Constants: `SESSION_MODEL = "memnoth-local"`, `DEFAULT_SESSION = "main"`.

## SessionStore API

| Method | Purpose |
|--------|---------|
| `new()` | Create with default name |
| `load_or_create(name)` | Open or create |
| `save(session)` | Write JSONL |
| `list()` | All sessions, sorted by recency |
| `recent()` | Most recent name |
| `next_name()` | Auto-generated next name |
| `rename(old, new)` | Rename |
| `delete(name)` | Remove |
| `record(...)` | Append message |
| `save_cwd(path)` / `load_cwd()` | Working directory |

## Turn Flow

```mermaid
graph TD
    INPUT["User input"] --> PARSER["Line parser<br/>app/parse_1..4.rs"]
    PARSER --> VERB["Verb enum"]
    VERB --> DISPATCH["commands::execute()"]
    DISPATCH --> PROVIDER["provider.rs<br/>run_turn()"]
    PROVIDER --> TOOLS["Tool loop<br/>vault, kg, read_file, …"]
    TOOLS --> ANSWER["Answer { text, tokens, rounds }"]
    ANSWER --> SESSION["Append to JSONL"]
    SESSION --> RENDER["Render in TUI"]

    style PROVIDER fill:#e91e63,color:#fff
    style VERB fill:#9c27b0,color:#fff
```

## Checkpoints

Power `/undo` and `/redo` in the TUI.

```
~/.memnoth/checkpoints/<session>/
├── 0.jsonl          Checkpoint 0 transcript
├── 0.json           Checkpoint 0 metadata
├── 1.jsonl          Checkpoint 1 transcript
├── 1.json           Checkpoint 1 metadata
└── cursor.json      Current position
```

**Rule:** Restores go to `<session>-rewind.jsonl`, never over the live transcript.

## Handoff

`session handoff` creates a declared bundle (`mn-session-handoff/1`):

| Field | Contents |
|-------|----------|
| `goal_state` | Current goal + plan |
| `repository_state` | Branch, dirty files, recent commits |
| `attempt_records` | What was tried |
| `verification_record` | Only checks that actually ran |
| `pending_approvals` | Awaiting human decision |

`session attach` reconciles: compares declared vs actual, refuses on state mismatch.

### Honesty Rules

- `strip_hidden_reasoning()` removes provider keys recursively
- `VerificationRecord` holds only executed checks, revision-stamped
- State mismatch → refusal, never silent overwrite

## Headless Modes

| Mode | Entry | Tools | Approver |
|------|-------|-------|----------|
| TUI session | `tui::run()` | Full | Present |
| `mn ask` | `ask::run()` | Read-only | Absent |
| `mn delegate` | `agent::run()` | Scoped | Absent (fails closed on writes) |
| `mn agents run` | Not implemented | — | Exits 8 |

## Related

- [../src/session.md](../src/session.md) — centralized session reference
- [../src/session/README.md](../../src/session/README.md) — inline docs
