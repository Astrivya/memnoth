# bin/ — Binary Targets

Single file. The `mn` alias for `memnoth`.

## Files

```
bin/
└── mn.rs    include!("../main.rs")
```

## Purpose

`Cargo.toml` declares two `[[bin]]` targets that must share one entry point:

| Binary | Path |
|--------|------|
| `memnoth` | `src/main.rs` |
| `mn` | `src/bin/mn.rs` |

`mn.rs` is a single `include!` directive. This ensures:

- The 16 MiB worker-thread wrapper is single-sourced
- The version string cannot drift between the two names
- Cargo's duplicate-bin warning is avoided (two distinct paths, one source)

**Rule:** Do not add logic here. Change `src/main.rs`.

---

**See also:** [docs/files/main_rs.md](../../docs/files/main_rs.md) for the shared entry point.
