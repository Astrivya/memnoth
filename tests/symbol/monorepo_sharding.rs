//! F108 — receipt checks for monorepo sharding / language coverage.
//!
//! Compiled with plain `rustc --test` as well as `cargo test`: the module is
//! pulled in by path so no change to `src/lib.rs` is needed to run these.
//! Every test reads the receipt returned by `matrix` / `run`, because the
//! receipt is the contract a caller actually sees.

#[path = "../../src/code/monorepo_sharding.rs"]
mod monorepo_sharding;

use monorepo_sharding::{SCHEMA, SUPPORTED_LANGS, Shard, Value, from_json, matrix, run};

fn shard(repo: &str, lang: &str, files: u64) -> Shard {
    Shard {
        repo: repo.to_owned(),
        lang: lang.to_owned(),
        files,
    }
}

fn num(receipt: &Value, key: &str) -> u64 {
    receipt
        .get(key)
        .and_then(Value::as_u64)
        .unwrap_or_else(|| panic!("receipt must carry a numeric {key}"))
}

fn row<'a>(receipt: &'a Value, lang: &str) -> &'a Value {
    receipt
        .get("languages")
        .and_then(Value::as_array)
        .expect("receipt must carry languages")
        .iter()
        .find(|row| row.get("lang") == Some(&Value::Str(lang.to_owned())))
        .unwrap_or_else(|| panic!("receipt must carry a {lang} row"))
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .expect("field must be an array")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// Rows reconcile with the totals, and every row carries its denominator.
#[test]
fn matrix_counts_reconcile() {
    let shards = vec![
        shard("a", "rust", 10),
        shard("b", "Rust", 5),
        shard("a", "python", 15),
    ];
    let receipt = matrix(&shards);

    assert_eq!(receipt.get("schema"), Some(&Value::Str(SCHEMA.to_owned())));
    assert_eq!(num(&receipt, "shards"), 3);
    assert_eq!(num(&receipt, "repos"), 2);
    assert_eq!(num(&receipt, "total_files"), 30);
    assert_eq!(num(&receipt, "supported_files"), 30);
    assert_eq!(num(&receipt, "unknown_files"), 0);
    assert_eq!(num(&receipt, "supported_shards"), 3);
    assert_eq!(num(&receipt, "unknown_shards"), 0);
    assert_eq!(receipt.get("empty"), Some(&Value::Bool(false)));
    assert_eq!(strings(&receipt, "unknown_langs"), Vec::<String>::new());

    let languages = receipt
        .get("languages")
        .and_then(Value::as_array)
        .expect("receipt must carry languages");
    let row_files: u64 = languages.iter().map(|row| num(row, "files")).sum();
    let row_shards: u64 = languages.iter().map(|row| num(row, "shards")).sum();
    assert_eq!(row_files, num(&receipt, "total_files"));
    assert_eq!(row_shards, num(&receipt, "shards"));
    assert_eq!(
        num(&receipt, "supported_files") + num(&receipt, "unknown_files"),
        num(&receipt, "total_files")
    );

    let rust = row(&receipt, "rust");
    assert_eq!(
        rust.get("coverage"),
        Some(&Value::Str("supported".to_owned()))
    );
    assert_eq!(num(rust, "files"), 15);
    assert_eq!(
        num(rust, "total_files"),
        30,
        "the denominator travels along"
    );
    assert_eq!(num(rust, "shards"), 2);
    assert_eq!(num(rust, "repos"), 2);
    assert_eq!(
        strings(rust, "repo_names"),
        vec!["a".to_owned(), "b".to_owned()]
    );

    let python = row(&receipt, "python");
    assert_eq!(num(python, "files"), 15);
    assert_eq!(num(python, "total_files"), 30);
    assert_eq!(num(python, "shards"), 1);
    assert_eq!(num(python, "repos"), 1);

    // The JSON entry point produces the same receipt from the same shards.
    let args = from_json(
        r#"{"shards":[{"repo":"a","lang":"rust","files":10},{"repo":"b","lang":"Rust","files":5},{"repo":"a","lang":"python","files":15}]}"#,
    )
    .expect("args parse as JSON");
    assert_eq!(run(&args).expect("shards produce a receipt"), receipt);
}

/// An unsupported language is named unknown, never folded into supported.
#[test]
fn unsupported_lang_named_unknown() {
    let shards = vec![
        shard("a", "rust", 10),
        shard("b", "cobol", 4),
        shard("c", "Cobol", 2),
    ];
    let receipt = matrix(&shards);

    assert_eq!(num(&receipt, "total_files"), 16);
    assert_eq!(num(&receipt, "supported_files"), 10);
    assert_eq!(num(&receipt, "unknown_files"), 6);
    assert_eq!(num(&receipt, "supported_shards"), 1);
    assert_eq!(num(&receipt, "unknown_shards"), 2);
    assert_eq!(
        strings(&receipt, "unknown_langs"),
        vec!["cobol".to_owned()],
        "the unsupported language is named in unknown_langs"
    );

    let cobol = row(&receipt, "cobol");
    assert_eq!(
        cobol.get("coverage"),
        Some(&Value::Str("unknown".to_owned()))
    );
    assert_eq!(cobol.get("supported"), Some(&Value::Bool(false)));
    assert_eq!(num(cobol, "files"), 6);
    assert_eq!(num(cobol, "total_files"), 16);
    assert_eq!(num(cobol, "shards"), 2);
    assert_eq!(num(cobol, "repos"), 2);

    let rust = row(&receipt, "rust");
    assert_eq!(
        rust.get("coverage"),
        Some(&Value::Str("supported".to_owned()))
    );
    assert_eq!(num(rust, "files"), 10);

    let rendered = receipt.to_json();
    assert!(
        rendered.contains(r#""lang":"cobol""#) && rendered.contains(r#""coverage":"unknown""#),
        "the rendered receipt names cobol as unknown coverage"
    );

    let args = from_json(
        r#"{"shards":[{"repo":"a","lang":"rust","files":10},{"repo":"b","lang":"cobol","files":4},{"repo":"c","lang":"Cobol","files":2}]}"#,
    )
    .expect("args parse as JSON");
    assert_eq!(run(&args).expect("shards produce a receipt"), receipt);
}

/// Empty input reports empty honestly: zeroed totals, no rows, no coverage.
#[test]
fn empty_is_honest() {
    let receipt = matrix(&[]);

    assert_eq!(receipt.get("schema"), Some(&Value::Str(SCHEMA.to_owned())));
    assert_eq!(num(&receipt, "shards"), 0);
    assert_eq!(num(&receipt, "repos"), 0);
    assert_eq!(num(&receipt, "total_files"), 0);
    assert_eq!(num(&receipt, "supported_files"), 0);
    assert_eq!(num(&receipt, "unknown_files"), 0);
    assert_eq!(num(&receipt, "supported_shards"), 0);
    assert_eq!(num(&receipt, "unknown_shards"), 0);
    assert_eq!(receipt.get("empty"), Some(&Value::Bool(true)));
    assert_eq!(strings(&receipt, "unknown_langs"), Vec::<String>::new());
    assert_eq!(receipt.get("languages"), Some(&Value::Arr(Vec::new())));
    assert!(
        !receipt.to_json().contains("\"coverage\""),
        "an empty matrix claims no language coverage at all"
    );

    // The supported universe is still stated, so absence reads as absence.
    let supported = strings(&receipt, "supported_langs");
    assert_eq!(supported.len(), SUPPORTED_LANGS.len());
    assert!(supported.iter().any(|lang| lang == "rust"));

    let args = from_json(r#"{"shards":[]}"#).expect("args parse as JSON");
    assert_eq!(run(&args).expect("empty shards produce a receipt"), receipt);
}
