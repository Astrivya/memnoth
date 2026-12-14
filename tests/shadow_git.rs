//! HA-46 — receipt tests for the shadow files checkpoint/restore core.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file
//! is modified; wiring `pub mod shadow_git;` into `lib.rs` is a later
//! step. Every test also drives `run` and reads its receipt, because
//! the receipt is the contract a caller actually sees.

#[allow(dead_code)]
#[path = "../src/shadow_git.rs"]
mod shadow_git;

use std::collections::BTreeMap;

use shadow_git::{Checkpoint, Value, restore, run, snapshot};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing field {key} in {value:?}"))
}

fn as_str(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("expected string, got {value:?}"))
}

fn as_bool(value: &Value) -> bool {
    value
        .as_bool()
        .unwrap_or_else(|| panic!("expected boolean, got {value:?}"))
}

fn as_num(value: &Value) -> u64 {
    value
        .as_num()
        .unwrap_or_else(|| panic!("expected number, got {value:?}"))
}

/// Canonical receipt encoding of a file map: paths sorted, bytes as
/// integer arrays. Mirrors what `run` emits in its `files` field.
fn files_value(files: &BTreeMap<String, Vec<u8>>) -> Value {
    Value::Obj(
        files
            .iter()
            .map(|(path, bytes)| {
                (
                    path.clone(),
                    Value::Arr(
                        bytes
                            .iter()
                            .map(|byte| Value::Num(u64::from(*byte)))
                            .collect(),
                    ),
                )
            })
            .collect(),
    )
}

#[test]
fn restore_is_byte_exact_including_binary_bytes() {
    let binary: Vec<u8> = vec![0x00, 0xff, 0xfe, 0x80, 0x1f, 0x8b, b'\n', 0x00];
    let mut source: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    source.insert("src/main.rs".to_owned(), b"fn main() {}\n".to_vec());
    source.insert("data/blob.bin".to_owned(), binary.clone());
    source.insert(
        "session.jsonl".to_owned(),
        b"{\"role\":\"user\"}\n".to_vec(),
    );

    let checkpoint = snapshot(&source);
    // Deep copy: mutating the source after the snapshot moves nothing.
    let mut mutated_source = source.clone();
    mutated_source.get_mut("data/blob.bin").unwrap()[0] = 0xaa;
    assert_eq!(
        checkpoint.files.get("data/blob.bin"),
        Some(&binary),
        "snapshot is a deep copy, unaffected by later source mutation"
    );

    let mut live = source.clone();
    live.insert(
        "src/main.rs".to_owned(),
        b"fn main() { todo!() }\n".to_vec(),
    );
    live.get_mut("data/blob.bin").unwrap().truncate(3);
    let live_before = live.clone();
    // session.jsonl is untouched, so exactly two paths change.

    let changed = restore(&checkpoint, &mut live);

    assert_eq!(changed, 2, "one rewritten text file, one truncated binary");
    assert_eq!(
        live, checkpoint.files,
        "live is byte-identical to the snapshot"
    );
    assert_eq!(
        live.get("data/blob.bin"),
        Some(&binary),
        "binary bytes (NUL, 0xff, gzip magic) restore exactly"
    );
    assert_eq!(
        live.get("session.jsonl").map(Vec::as_slice),
        Some(b"{\"role\":\"user\"}\n".as_slice()),
        "a JSONL file restores as one file among the files, no special case"
    );

    let receipt = run(&Value::Obj(vec![
        ("op".to_owned(), Value::Str("restore".to_owned())),
        ("checkpoint".to_owned(), files_value(&checkpoint.files)),
        ("live".to_owned(), files_value(&live_before)),
    ]))
    .expect("restore must produce a receipt");
    assert_eq!(as_str(field(&receipt, "schema")), shadow_git::SCHEMA);
    assert_eq!(as_str(field(&receipt, "op")), "restore");
    assert!(as_bool(field(&receipt, "ok")));
    assert_eq!(as_num(field(&receipt, "changed")), 2);
    assert_eq!(as_num(field(&receipt, "file_count")), 3);
    let expected_bytes: u64 = checkpoint
        .files
        .values()
        .map(|bytes| bytes.len() as u64)
        .sum();
    assert_eq!(as_num(field(&receipt, "total_bytes")), expected_bytes);
    assert_eq!(
        field(&receipt, "files"),
        &files_value(&checkpoint.files),
        "receipt files are the restored bytes, byte for byte"
    );
    assert!(
        receipt.to_json_string().contains("\"changed\":2"),
        "receipt renders the changed count: {}",
        receipt.to_json_string()
    );
}

#[test]
fn added_file_is_removed_on_restore() {
    let mut source: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    source.insert("a.txt".to_owned(), b"alpha".to_vec());
    source.insert("b.bin".to_owned(), vec![1, 2, 3]);

    let checkpoint = Checkpoint::snapshot(&source);
    let mut live = source.clone();
    live.insert(
        "scratch.tmp".to_owned(),
        b"written after the snapshot".to_vec(),
    );
    let live_before = live.clone();

    let changed = checkpoint.restore(&mut live);

    assert_eq!(changed, 1, "only the added file changed");
    assert!(
        !live.contains_key("scratch.tmp"),
        "a file added since the snapshot is removed"
    );
    assert_eq!(live, checkpoint.files);

    let receipt = run(&Value::Obj(vec![
        ("op".to_owned(), Value::Str("restore".to_owned())),
        ("checkpoint".to_owned(), files_value(&checkpoint.files)),
        ("live".to_owned(), files_value(&live_before)),
    ]))
    .expect("restore must produce a receipt");
    assert_eq!(as_str(field(&receipt, "schema")), shadow_git::SCHEMA);
    assert_eq!(as_str(field(&receipt, "op")), "restore");
    assert!(as_bool(field(&receipt, "ok")));
    assert_eq!(as_num(field(&receipt, "changed")), 1);
    assert_eq!(as_num(field(&receipt, "file_count")), 2);
    assert_eq!(as_num(field(&receipt, "total_bytes")), 8);
    assert_eq!(field(&receipt, "files"), &files_value(&checkpoint.files));
    assert!(
        !receipt.to_json_string().contains("scratch.tmp"),
        "the removed file appears nowhere in the receipt: {}",
        receipt.to_json_string()
    );
}

#[test]
fn empty_checkpoint_clears_live() {
    let checkpoint = snapshot(&BTreeMap::new());
    assert!(checkpoint.files.is_empty());

    let mut live: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    live.insert("keep.txt".to_owned(), b"was here".to_vec());
    live.insert("nested/data.bin".to_owned(), vec![0xde, 0xad]);
    let live_before = live.clone();

    let changed = restore(&checkpoint, &mut live);

    assert_eq!(changed, 2, "every live file was removed");
    assert!(live.is_empty(), "an empty checkpoint clears the live map");

    let receipt = run(&Value::Obj(vec![
        ("op".to_owned(), Value::Str("restore".to_owned())),
        ("checkpoint".to_owned(), files_value(&checkpoint.files)),
        ("live".to_owned(), files_value(&live_before)),
    ]))
    .expect("restore must produce a receipt");
    assert_eq!(as_str(field(&receipt, "schema")), shadow_git::SCHEMA);
    assert_eq!(as_str(field(&receipt, "op")), "restore");
    assert!(as_bool(field(&receipt, "ok")));
    assert_eq!(as_num(field(&receipt, "changed")), 2);
    assert_eq!(as_num(field(&receipt, "file_count")), 0);
    assert_eq!(as_num(field(&receipt, "total_bytes")), 0);
    assert_eq!(
        field(&receipt, "files"),
        &Value::Obj(Vec::new()),
        "receipt files are empty: live was cleared"
    );
    assert!(
        receipt.to_json_string().contains("\"files\":{}"),
        "receipt renders the cleared map: {}",
        receipt.to_json_string()
    );
}
