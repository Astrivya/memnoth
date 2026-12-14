//! Wave-6 HA-06 — completions parity between generated shells and expected shells.
//!
//! This is a pure core. It answers one narrow question in both directions:
//! is a completion generated for every expected shell, and is no completion
//! generated for a shell that is not expected? Every input arrives as a
//! value; there is no I/O, no clock, no network and no model work.
//!
//! The module is self-contained — it depends only on `anyhow` and `serde_json`
//! and names no other module — so it can be compiled on its own or pulled into
//! a test directly with `#[path]`.
//!
//! # Verdict rules
//!
//! * Shells are identifiers as data: plain strings such as `"bash"`, `"zsh"`,
//!   `"fish"` and `"powershell"`, compared exactly. No shell enum is parsed
//!   and no filesystem path is consulted.
//! * An expected shell with no generated completion is named in
//!   `missing_shell`; a generated shell that was not expected — a phantom
//!   alias — is named in `phantom_shell`. Neither direction is dropped: a
//!   shell users were promised but never given and a shell nobody asked for
//!   are the same defect seen from opposite sides.
//! * Both name lists are sorted and de-duplicated, so a repeated shell is one
//!   mismatch, not two, and the order inputs arrive in never changes the
//!   receipt.
//! * `clean` is true only when both lists are empty, that is, only when the
//!   generated set and the expected set are equal.

use std::collections::BTreeSet;

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-completion-parity/1";

/// The shells a complete completion set is expected to cover, as data.
pub const EXPECTED_SHELLS: [&str; 4] = ["bash", "fish", "powershell", "zsh"];

/// Compare `generated` shells against `expected` shells and return a parity
/// receipt.
///
/// `missing_shell` names the expected shells no generated completion covers;
/// `phantom_shell` names the generated shells that were not expected. Both
/// lists are sorted by name, duplicates in either input collapse to one
/// entry, and `matched` counts the shells present on both sides.
pub fn check(generated: &[String], expected: &[String]) -> Value {
    let generated_set: BTreeSet<&str> = generated.iter().map(String::as_str).collect();
    let expected_set: BTreeSet<&str> = expected.iter().map(String::as_str).collect();

    let missing_shell: Vec<&str> = expected_set.difference(&generated_set).copied().collect();
    let phantom_shell: Vec<&str> = generated_set.difference(&expected_set).copied().collect();

    let clean = missing_shell.is_empty() && phantom_shell.is_empty();
    let matched = expected_set.len() - missing_shell.len();

    json!({
        "kind": "completion_parity",
        "schema": SCHEMA,
        "status": if clean { "clean" } else { "mismatch" },
        "clean": clean,
        "ok": clean,
        "total_generated": generated_set.len(),
        "total_expected": expected_set.len(),
        "generated_count": generated_set.len(),
        "expected_count": expected_set.len(),
        "matched": matched,
        "missing_shell": missing_shell,
        "missing_shells": missing_shell,
        "missing": missing_shell,
        "phantom_shell": phantom_shell,
        "phantom_shells": phantom_shell,
        "phantom": phantom_shell,
        "missing_count": missing_shell.len(),
        "phantom_count": phantom_shell.len(),
    })
}

/// Parse one array-of-strings field from `args`, defaulting to empty when the
/// field (and its aliases) are absent. `field` names the input in errors.
fn parse_names(args: &Value, names: &[&str]) -> Result<Vec<String>> {
    let Some(field) = names.iter().find_map(|name| args.get(name)) else {
        return Ok(Vec::new());
    };
    let name = names
        .iter()
        .find(|name| args.get(**name).is_some())
        .expect("field found above");
    let entries = field
        .as_array()
        .ok_or_else(|| anyhow!("'{name}' must be an array"))?;
    entries
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("each '{name}' entry must be a string"))
        })
        .collect()
}

/// CLI-shaped entry point: compare generated shells against expected shells
/// and return the parity receipt from [`check`].
///
/// Input is an object with two optional fields:
///
/// * `generated` (alias `generated_shells`) — the shell identifiers a
///   completion was generated for, such as `"bash"` or `"fish"`.
/// * `expected` (alias `expected_shells` or `shells`) — the shell
///   identifiers expected to have a completion, in the same string shape.
///
/// Errors on malformed input, so a bad call can never be mistaken for a
/// healthy, empty check.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() && !args.is_null() {
        return Err(anyhow!("'args' must be an object"));
    }
    let generated = parse_names(args, &["generated", "generated_shells"])?;
    let expected = parse_names(args, &["expected", "expected_shells", "shells"])?;
    Ok(check(&generated, &expected))
}
