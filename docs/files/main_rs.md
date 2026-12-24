# src/main.rs — Process Entry

The door for both binaries. `src/bin/mn.rs` does `include!("../main.rs")`, so `memnoth` and `mn` cannot drift.

**Location:** `src/main.rs` · **Lines:** 305

## main() Flow

```rust
fn main() -> std::process::ExitCode
```

```
1.  StartupTrace::new(startup_trace_enabled())
    Gated strictly on MEMNOTH_STARTUP_TRACE=1.
    Emits [startup-trace] <milestone> elapsed_ms=<n>

2.  log_config() → Option<LogConfig { directive }>
    Precedence: MEMNOTH_LOG → RUST_LOG → MEMNOTH_DEBUG=1 (→ "info")
    Blank/whitespace values fall through.

3.  If logging asked → install_panic_hook()
    Prints [panic] thread '<name>' <message> at <file>:<line>:<col>
    Then Backtrace::capture() or note: run with RUST_BACKTRACE=1

4.  Worker thread (16 MiB stack)
    std::thread::Builder::new()
        .name("memnoth")
        .stack_size(16 * 1024 * 1024)
        .spawn(move || { trace.mark("run_entry"); memnoth::run() })

    Why: clap's recursive verb tree overflows Windows' 1 MB default
    main stack (STATUS_STACK_OVERFLOW on mn --version in debug builds).

5.  Join thread → trace.mark("run_done") → ExitCode from memnoth::run()

6.  Spawn failure → print "memnoth: cannot start: {err}" → ExitCode::FAILURE
```

## Diagram

```mermaid
graph TD
    START["Process start"] --> TRACE["StartupTrace"]
    TRACE --> LOG["log_config()"]
    LOG --> PANIC["install_panic_hook()<br/>(if logging)"]
    PANIC --> SPAWN["Spawn worker thread<br/>16 MiB stack"]
    SPAWN --> RUN["memnoth::run()"]
    RUN --> JOIN["Join thread"]
    JOIN --> EXIT["ExitCode"]

    SPAWN -->|spawn fail| FAIL["ExitCode::FAILURE"]

    style SPAWN fill:#2196f3,color:#fff
    style RUN fill:#e91e63,color:#fff
```

## Why a Worker Thread

Windows defaults to a 1 MB main thread stack. Clap's recursive verb tree (92 variants, nested sub-actions) exceeds this in debug builds. The 16 MiB worker thread eliminates `STATUS_STACK_OVERFLOW`.

The main thread only joins — it does no work.

## Logging

| Env Var | Effect |
|---------|--------|
| `MEMNOTH_LOG` | Highest priority: tracing directive |
| `RUST_LOG` | Standard: tracing directive |
| `MEMNOTH_DEBUG=1` | Maps to `"info"` (strict `=1` check) |

The tracing subscriber is not yet a dependency — today this directive only gates the panic hook.

## Tests

7 tests: startup-trace strictness, log-config precedence/fall-through, `MEMNOTH_DEBUG` strict mapping, panic line shape, backtrace note, trace line format.

---

**See also:** [docs/files/main_rs.md](../../docs/files/main_rs.md) · [src/bin/README.md](../../src/bin/README.md)
