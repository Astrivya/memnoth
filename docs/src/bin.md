# bin/ — Centralized Reference

Deep-dive companion to [src/bin/README.md](../../src/bin/README.md).

## The Include Pattern

```rust
// src/bin/mn.rs (457 bytes)
// mn is the short name for the same product as memnoth.
// Do not add logic here; change src/main.rs.
include!("../main.rs");
```

## Why

| Problem | Solution |
|---------|----------|
| Two `[[bin]]` targets, one entry point | `include!` compiles `main.rs` into `mn`'s crate root |
| Cargo duplicate-bin warning | Two distinct paths, one source |
| Version drift between `memnoth` and `mn` | Impossible — single source |

## Cargo.toml Declaration

```toml
[[bin]]
name = "memnoth"
path = "src/main.rs"

[[bin]]
name = "mn"
path = "src/bin/mn.rs"
```

## What main.rs Provides

- 16 MiB worker thread (Windows stack overflow prevention)
- Startup trace (`MEMNOTH_STARTUP_TRACE=1`)
- Logging config (`MEMNOTH_LOG` → `RUST_LOG` → `MEMNOTH_DEBUG`)
- Panic hook
- `memnoth::run()` invocation
- Exit code propagation

**Rule:** Do not add logic to `mn.rs`. Change `src/main.rs`.

---

**Back:** [src/README.md](../README.md) · **File doc:** [../files/main_rs.md](../files/main_rs.md)
