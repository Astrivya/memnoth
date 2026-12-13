//! F150 — receipt tests for the cross-host namespace resolver.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test tests/cross_host_namespace.rs` as well as under `cargo test`.
//! No existing crate file is modified by this suite.

// The tests exercise resolution and reporting; allow dead code for the parts
// of the module this file does not call.
#[allow(dead_code)]
#[path = "../src/cross_host_namespace.rs"]
mod cross_host_namespace;

use cross_host_namespace::{Args, Binding, Value, resolve, run};

/// Pull a named field out of a receipt object, failing loudly if it is missing.
fn field<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    match receipt {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("receipt has no {key} field: {receipt:?}")),
        other => panic!("receipt is not an object: {other:?}"),
    }
}

fn is_true(value: &Value) -> bool {
    matches!(value, Value::Bool(true))
}

#[test]
fn same_repo_resolves_in_subdir() {
    let bindings = vec![Binding::new(
        "/work/acme-api",
        "acme-api-a1b2c3d4",
        "binding-hash-aaa",
    )];
    let cwd = "/work/acme-api/crates/server/src";

    let direct = resolve(&bindings, cwd).expect("a binding must resolve from a subdir");
    assert_eq!(direct.repo, "/work/acme-api");
    assert_eq!(direct.vault, "acme-api-a1b2c3d4");
    assert_eq!(direct.hash, "binding-hash-aaa");

    let receipt = run(&Args {
        bindings: bindings.clone(),
        cwd: cwd.to_owned(),
    })
    .expect("resolution receipt");
    assert!(is_true(field(&receipt, "resolved")));
    assert!(!is_true(field(&receipt, "fail_closed")));
    assert_eq!(field(&receipt, "source"), &Value::Str("binding".to_owned()));
    assert_eq!(
        field(&receipt, "repo"),
        &Value::Str("/work/acme-api".to_owned())
    );
    assert_eq!(
        field(&receipt, "vault"),
        &Value::Str("acme-api-a1b2c3d4".to_owned())
    );
    assert_eq!(
        field(&receipt, "hash"),
        &Value::Str("binding-hash-aaa".to_owned())
    );

    // The root and a deep subdirectory must resolve to the same vault — that is
    // the "same vault in every tool" promise, independent of the launch cwd.
    let from_root = run(&Args {
        bindings,
        cwd: "/work/acme-api".to_owned(),
    })
    .expect("root receipt");
    assert_eq!(field(&from_root, "vault"), field(&receipt, "vault"));
    assert_eq!(field(&from_root, "hash"), field(&receipt, "hash"));
    assert_eq!(field(&from_root, "source"), field(&receipt, "source"));

    // Separator style is host-specific; a Windows-style cwd resolves the same
    // binding without a frozen path in the host's config.
    let windows_style = resolve(
        &[Binding::new(
            "C:/work/acme-api",
            "acme-api-a1b2c3d4",
            "binding-hash-aaa",
        )],
        r"C:\work\acme-api\crates\server\src",
    )
    .expect("a Windows-style cwd must resolve the same binding");
    assert_eq!(windows_style.vault, "acme-api-a1b2c3d4");
}

#[test]
fn closest_binding_wins() {
    let bindings = vec![
        Binding::new("/work/mono", "mono-root", "hash-root"),
        Binding::new("/work/mono/services/api", "mono-api", "hash-api"),
    ];
    let cwd = "/work/mono/services/api/src";

    let direct = resolve(&bindings, cwd).expect("the nested binding must resolve");
    assert_eq!(direct.vault, "mono-api");
    assert_eq!(direct.repo, "/work/mono/services/api");
    assert_eq!(direct.hash, "hash-api");

    let receipt = run(&Args {
        bindings: bindings.clone(),
        cwd: cwd.to_owned(),
    })
    .expect("nested resolution receipt");
    assert!(is_true(field(&receipt, "resolved")));
    assert_eq!(field(&receipt, "vault"), &Value::Str("mono-api".to_owned()));
    assert_eq!(
        field(&receipt, "repo"),
        &Value::Str("/work/mono/services/api".to_owned())
    );
    assert_eq!(field(&receipt, "hash"), &Value::Str("hash-api".to_owned()));

    // A sibling still under the root but outside the nested repo gets the root
    // binding, never the nearer-in-the-list but farther-in-the-tree one.
    let outer = run(&Args {
        bindings: bindings.clone(),
        cwd: "/work/mono/services/web/src".to_owned(),
    })
    .expect("outer resolution receipt");
    assert_eq!(field(&outer, "vault"), &Value::Str("mono-root".to_owned()));

    // Reversing the list does not change which binding is closest.
    let mut reversed = bindings;
    reversed.reverse();
    let from_reversed = resolve(&reversed, cwd).expect("nested binding after reverse");
    assert_eq!(from_reversed.vault, "mono-api");
}

#[test]
fn no_binding_fails_closed() {
    let bindings = vec![Binding::new("/work/other", "other-vault", "hash-other")];
    let cwd = "/work/unbound/deep/path";

    assert!(
        resolve(&bindings, cwd).is_none(),
        "an unbound directory must not resolve to any vault"
    );

    let receipt = run(&Args {
        bindings,
        cwd: cwd.to_owned(),
    })
    .expect("an unresolved cwd still gets an honest receipt");
    assert!(is_true(field(&receipt, "fail_closed")));
    assert!(!is_true(field(&receipt, "resolved")));
    assert_eq!(field(&receipt, "source"), &Value::Str("none".to_owned()));
    assert_eq!(field(&receipt, "repo"), &Value::Null);
    assert_eq!(field(&receipt, "vault"), &Value::Null);
    assert_eq!(field(&receipt, "hash"), &Value::Null);
    assert_eq!(field(&receipt, "cwd"), &Value::Str(cwd.to_owned()));

    // No vault name is fabricated: a host reading this cannot silently fall
    // back to a personal vault and then claim the repo was bound.
    let json = receipt.to_json_string();
    assert!(
        !json.contains("vault\":\""),
        "no vault name in receipt: {json}"
    );
}
