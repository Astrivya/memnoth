//! MC-32 — receipt checks for host-discovery tiers and evidence.
//!
//! Compiled with plain `rustc --test` as well as `cargo test`: the module is
//! pulled in by path so no change to `src/lib.rs` is needed to run these.
//! Every test reads the receipt returned by `run`, because the receipt is
//! the contract a caller actually sees.

#[path = "../src/host_discovery.rs"]
mod host_discovery;

use std::collections::BTreeMap;

use host_discovery::{Candidate, SCHEMA, Value, discover, from_json, run, tier};

fn cand(path: &str, exists: bool, version_ok: bool, env_named: bool) -> Candidate {
    Candidate {
        path: path.to_owned(),
        exists,
        version_ok,
        env_named,
    }
}

fn args_for(cands: &[Candidate]) -> Value {
    let rows = cands
        .iter()
        .map(|c| {
            Value::Obj(BTreeMap::from([
                ("path".to_owned(), Value::Str(c.path.clone())),
                ("exists".to_owned(), Value::Bool(c.exists)),
                ("version_ok".to_owned(), Value::Bool(c.version_ok)),
                ("env_named".to_owned(), Value::Bool(c.env_named)),
            ]))
        })
        .collect();
    Value::Obj(BTreeMap::from([(
        "candidates".to_owned(),
        Value::Arr(rows),
    )]))
}

fn group<'a>(receipt: &'a Value, tier_name: &str) -> &'a [Value] {
    receipt
        .get("tiers")
        .and_then(|tiers| tiers.get(tier_name))
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("receipt carries a {tier_name} group"))
}

fn find_entry<'a>(receipt: &'a Value, path: &str) -> &'a Value {
    for tier_name in host_discovery::TIERS {
        for entry in group(receipt, tier_name) {
            if entry.get("path").and_then(Value::as_str) == Some(path) {
                return entry;
            }
        }
    }
    panic!("receipt carries an entry for {path}");
}

fn evidence_names(entry: &Value) -> Vec<String> {
    entry
        .get("evidence")
        .and_then(Value::as_array)
        .expect("every entry names its evidence")
        .iter()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect()
}

/// One candidate per tier: each lands in exactly its tier, in `tier()`, in
/// the counts and in the groups, and the counts add up to the total.
#[test]
fn all_tiers_classified() {
    let cands = [
        cand("/opt/host-a", true, true, true),
        cand("/opt/host-b", true, true, false),
        cand("/opt/host-c", true, false, false),
        cand("/opt/host-d", false, false, false),
    ];

    assert_eq!(tier(&cands[0]), "Confirmed");
    assert_eq!(tier(&cands[1]), "Likely");
    assert_eq!(tier(&cands[2]), "Possible");
    assert_eq!(tier(&cands[3]), "Unknown");

    let receipt = run(&args_for(&cands)).expect("four candidates produce a receipt");
    assert_eq!(receipt.get("schema"), Some(&Value::Str(SCHEMA.to_owned())));
    assert_eq!(receipt.get("total"), Some(&Value::Num(4)));

    let counts = receipt.get("counts").expect("receipt carries counts");
    for (name, path) in [
        ("Confirmed", "/opt/host-a"),
        ("Likely", "/opt/host-b"),
        ("Possible", "/opt/host-c"),
        ("Unknown", "/opt/host-d"),
    ] {
        assert_eq!(counts.get(name), Some(&Value::Num(1)), "{name} count");
        let rows = group(&receipt, name);
        assert_eq!(rows.len(), 1, "{name} group size");
        assert_eq!(rows[0].get("path"), Some(&Value::Str(path.to_owned())));
        assert_eq!(rows[0].get("tier"), Some(&Value::Str(name.to_owned())));
    }
}

/// Every entry names the evidence actually present for it — and only that:
/// a bare existing path names `exists` alone, a named-but-missing path
/// names `env_named` while staying `Unknown`, and a candidate with no
/// signal names nothing.
#[test]
fn evidence_named_per_candidate() {
    let cands = [
        cand("/opt/full", true, true, true),
        cand("/opt/no-env", true, true, false),
        cand("/opt/exists-env", true, false, true),
        cand("/opt/bare", true, false, false),
        cand("/opt/named-gone", false, false, true),
        cand("/opt/gone", false, false, false),
    ];

    let receipt = run(&args_for(&cands)).expect("candidates produce a receipt");

    let cases: [(&str, &str, &[&str]); 6] = [
        (
            "/opt/full",
            "Confirmed",
            &["exists", "version_ok", "env_named"],
        ),
        ("/opt/no-env", "Likely", &["exists", "version_ok"]),
        ("/opt/exists-env", "Possible", &["exists", "env_named"]),
        ("/opt/bare", "Possible", &["exists"]),
        ("/opt/named-gone", "Unknown", &["env_named"]),
        ("/opt/gone", "Unknown", &[]),
    ];
    for (path, want_tier, want_evidence) in cases {
        let entry = find_entry(&receipt, path);
        assert_eq!(
            entry.get("tier"),
            Some(&Value::Str(want_tier.to_owned())),
            "{path} tier"
        );
        assert_eq!(
            evidence_names(entry),
            want_evidence
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>(),
            "{path} evidence"
        );
    }

    let full = find_entry(&receipt, "/opt/full");
    assert_eq!(full.get("exists"), Some(&Value::Bool(true)));
    assert_eq!(full.get("version_ok"), Some(&Value::Bool(true)));
    assert_eq!(full.get("env_named"), Some(&Value::Bool(true)));
    let gone = find_entry(&receipt, "/opt/gone");
    assert_eq!(gone.get("exists"), Some(&Value::Bool(false)));
    assert!(
        receipt
            .to_json()
            .contains(r#""evidence":["exists","version_ok","env_named"]"#),
        "the rendered receipt names the confirmed candidate's full evidence"
    );
}

/// An empty candidate list is an honest empty receipt: four empty groups,
/// four zero counts and a zero total — measured nothing — while args with
/// no `candidates` at all are refused instead of reading as empty.
#[test]
fn empty_is_honest() {
    let receipt = run(&args_for(&[])).expect("an empty array produces a receipt");

    assert_eq!(receipt.get("schema"), Some(&Value::Str(SCHEMA.to_owned())));
    assert_eq!(receipt.get("total"), Some(&Value::Num(0)));
    let counts = receipt.get("counts").expect("receipt carries counts");
    for name in host_discovery::TIERS {
        assert_eq!(counts.get(name), Some(&Value::Num(0)), "{name} count");
        assert!(
            group(&receipt, name).is_empty(),
            "{name} group is present and empty"
        );
    }
    assert_eq!(
        discover(&[]),
        receipt,
        "`discover` and `run` agree on the empty receipt"
    );
    let parsed = from_json(r#"{"candidates":[]}"#).expect("empty args parse as JSON");
    assert_eq!(
        run(&parsed).expect("parsed empty args produce the same receipt"),
        receipt
    );

    let no_args = Value::Obj(BTreeMap::new());
    assert!(
        run(&no_args).is_err(),
        "missing candidates is refused, not empty"
    );
}
