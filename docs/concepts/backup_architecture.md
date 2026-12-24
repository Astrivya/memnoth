# Backup & Restore

Gzip compression, SQLite copy, and the round-trip guarantee.

## Flow

```mermaid
graph TD
    subgraph "Backup"
        SRC["vault.db"] --> ENCODER["flate2::GzEncoder"]
        ENCODER --> GZIP["vault.db.gz<br/>magic: 1f 8b"]
    end

    subgraph "Restore"
        DETECT{"Magic bytes<br/>1f 8b?"}
        DETECT -->|yes| DECODER["GzDecoder"]
        DETECT -->|no| COPY["Byte-for-byte SQLite copy"]
        DECODER --> OUT["vault.db"]
        COPY --> OUT
    end

    GZIP --> DETECT

    style ENCODER fill:#2196f3,color:#fff
    style DECODER fill:#4caf50,color:#fff
```

## Implementation

### Backup (src/vault/mod.rs)

```rust
// Writes a real gzip stream
let encoder = flate2::write::GzEncoder::new(file, Compression::default());
// ... write SQLite bytes through encoder
```

### Restore (src/vault/mod.rs)

```rust
// Detects by magic bytes
let magic = read_2_bytes(&mut file);
if magic == [0x1f, 0x8b] {
    // GzDecoder path
    let decoder = flate2::read::GzDecoder::new(file);
    // ... decompress to SQLite
} else {
    // Byte-for-byte copy
    // ... direct SQLite copy
}
```

## Guarantees

| Guarantee | Mechanism |
|-----------|-----------|
| Round trip | `backup → restore` produces identical SQLite |
| Plain backup | Byte-for-byte SQLite copy (no compression) |
| Compressed backup | Real gzip stream, detectable by magic |
| Compression detection | Magic bytes `1f 8b`, not file extension |

## Tests

`tests/cli/exit_codes.rs` drives the round trip end to end:

1. Create backup (gzip)
2. Restore from backup
3. Assert SQLite contents match
4. Also assert plain backup stays byte-for-byte SQLite

**Note:** Despite the file name, this test covers gzip backup, not exit codes.

## Constants

| Constant | Value |
|----------|-------|
| Magic bytes | `1f 8b` |
| Compression | `flate2::Compression::default()` |

## Related

- [../src/vault.md](../src/vault.md) — vault reference
- [../src/vault/README.md](../../src/vault/README.md) — inline docs
