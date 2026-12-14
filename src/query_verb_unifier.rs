//! Wave-6 F105 — symbol-query IR: one honest engine, many spellings.
//!
//! The item asks for one honest engine to replace a scattered set of verb
//! and tool spellings, with parity fixtures against the legacy surface
//! and uniform precision labels. This module is the bounded, I/O-free
//! core of that admission surface.
//!
//! A caller supplies `declared_precision` and a list of `aliases`, each
//! naming a legacy spelling, the one canonical `target` it resolves to,
//! and the `precision` label it claims. An alias is admitted only when its
//! label equals the declared one; that is what "uniform" means here. A
//! different label is label drift and is refused by the alias name, never
//! silently relabelled to the declared value. An alias name resolving to
//! two different targets is ambiguous and refused by name as well.
//!
//! `fixtures` are parity rows of `{alias, expected_target}`. They are
//! compared against the admitted table and mismatches are reported by
//! fixture name — never hidden and never treated as a hit.
//!
//! Pure over its arguments: no index, filesystem, network, clock or
//! model. Only `anyhow` and `serde_json` are used, so a test includes
//! this file by path and compiles it with plain `rustc --test` before
//! `lib.rs` wiring.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-query-verb-unifier/1";

/// One legacy spelling entering the single engine.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Alias {
    name: String,
    target: String,
    precision: String,
}

fn req_str(raw: &Value, key: &str) -> Result<String> {
    match raw.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => bail!("`{key}` must be a string"),
    }
}

fn read_aliases(raw: &Value) -> Result<Vec<Alias>> {
    let items = match raw.get("aliases") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => bail!("`aliases` must be an array"),
    };
    items
        .iter()
        .map(|item| {
            if !item.is_object() {
                bail!("each alias must be an object");
            }
            Ok(Alias {
                name: req_str(item, "name")?,
                target: req_str(item, "target")?,
                precision: req_str(item, "precision")?,
            })
        })
        .collect()
}

/// CLI-shaped entry point for the single query admission surface.
///
/// Reads `{"declared_precision": str, "aliases": [{name, target,
/// precision}, ...], "fixtures": [{alias, expected_target}, ...]}`.
/// The receipt carries `schema`, the admitted aliases, `uniform`, and a
/// `parity` object with `matches`, `mismatches` and the mismatching
/// fixture names. With no aliases it carries `empty: true` and claims no
/// coverage of the legacy surface.
///
/// # Errors
///
/// Refuses an alias whose precision differs from the declared one,
/// naming the alias and both labels, and refuses an alias name that
/// resolves to two different targets.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("a query-verb-unifier call needs a JSON object");
    }
    let declared = req_str(input, "declared_precision")?;
    let aliases = read_aliases(input)?;

    // One name, one target, one label: otherwise refuse by name.
    let mut admitted: Vec<Value> = Vec::new();
    let mut targets: Vec<(String, String)> = Vec::new();
    for alias in &aliases {
        if alias.precision != declared {
            bail!(
                "alias `{}` refused: precision label `{}` differs from declared `{}`",
                alias.name,
                alias.precision,
                declared
            );
        }
        if let Some((_, prior)) = targets.iter().find(|(name, _)| name == &alias.name) {
            if prior != &alias.target {
                bail!(
                    "alias `{}` refused: resolves to both `{}` and `{}`",
                    alias.name,
                    prior,
                    alias.target
                );
            }
            continue;
        }
        targets.push((alias.name.clone(), alias.target.clone()));
        admitted.push(json!({
            "name": alias.name,
            "target": alias.target,
            "precision": alias.precision,
        }));
    }

    let mut matches = 0usize;
    let mut mismatching: Vec<Value> = Vec::new();
    if let Some(raw) = input.get("fixtures") {
        match raw {
            Value::Null => {}
            Value::Array(items) => {
                for item in items {
                    if !item.is_object() {
                        bail!("each fixture must be an object");
                    }
                    let alias = req_str(item, "alias")?;
                    let expected = req_str(item, "expected_target")?;
                    let actual = targets
                        .iter()
                        .find(|(name, _)| name == &alias)
                        .map(|(_, target)| target.as_str());
                    if actual == Some(expected.as_str()) {
                        matches += 1;
                    } else {
                        // An unadmitted alias is a mismatch, not a hit.
                        mismatching.push(json!({
                            "alias": alias,
                            "expected_target": expected,
                            "actual_target": actual,
                        }));
                    }
                }
            }
            _ => bail!("`fixtures` must be an array"),
        }
    }
    let mismatches = mismatching.len();
    Ok(json!({
        "schema": SCHEMA,
        "declared_precision": declared,
        "aliases": admitted,
        "uniform": true,
        "parity": {
            "matches": matches,
            "mismatches": mismatches,
            "mismatching": mismatching,
        },
        "empty": admitted.is_empty(),
    }))
}
