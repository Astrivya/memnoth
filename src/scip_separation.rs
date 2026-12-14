//! Wave-6 F107 — precise import: keep compiler and lexical tiers apart.
//!
//! The item's proof gate is separation between the compiler-grade tier
//! and the lexical tier, with the rule that a precise import is never
//! relabelled. This module is the bounded, I/O-free core of that gate.
//!
//! An occurrence carries a `symbol`, a `tier` (`scip` or `lexical`) and
//! the `source` it came from (`compiler` or `lexical`). The two tiers are
//! kept in separate receipt arrays. A `scip` tier is admitted only from a
//! compiler source, and a `lexical` tier only from a lexical source; any
//! other pairing is a forbidden relabel and is refused by symbol name.
//! The receipt's `relabelled` flag is always false because a mismatched
//! row would have been refused instead of being quietly retiered.
//!
//! No claim is made about what any index contains — the module only
//! separates and checks the rows it is given.
//!
//! Pure over its arguments: no index file, filesystem, network, clock or
//! model. Only `anyhow` and `serde_json` are used, so a test includes this
//! file by path and compiles it with plain `rustc --test` before `lib.rs`
//! wiring.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-scip-separation/1";

/// One imported occurrence and the tier it claims.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Occurrence {
    symbol: String,
    tier: String,
    source: String,
}

fn req_str(raw: &Value, key: &str) -> Result<String> {
    match raw.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => bail!("`{key}` must be a string"),
    }
}

fn read_occurrences(raw: &Value) -> Result<Vec<Occurrence>> {
    let items = match raw.get("occurrences") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => bail!("`occurrences` must be an array"),
    };
    items
        .iter()
        .map(|item| {
            if !item.is_object() {
                bail!("each occurrence must be an object");
            }
            Ok(Occurrence {
                symbol: req_str(item, "symbol")?,
                tier: req_str(item, "tier")?,
                source: req_str(item, "source")?,
            })
        })
        .collect()
}

/// CLI-shaped entry point: separate the two precision tiers.
///
/// Reads `{"occurrences": [{symbol, tier, source}, ...]}`. The receipt
/// carries `schema`, a `scip` array and a `lexical` array, their counts,
/// `relabelled: false`, `separated: true` and `empty`. With no rows it
/// claims no coverage of any index.
///
/// # Errors
///
/// Refuses an unknown tier or source by symbol name, and refuses a
/// pairing that would relabel one tier as the other, naming the symbol,
/// tier and source. No row is ever emitted with a changed tier.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("a scip-separation call needs a JSON object");
    }
    let occurrences = read_occurrences(input)?;
    let mut scip: Vec<Value> = Vec::new();
    let mut lexical: Vec<Value> = Vec::new();

    for occ in &occurrences {
        let expected_source = match occ.tier.as_str() {
            "scip" => "compiler",
            "lexical" => "lexical",
            _ => bail!(
                "symbol `{}` refused: unknown tier `{}`",
                occ.symbol,
                occ.tier
            ),
        };
        if occ.source != expected_source {
            bail!(
                "symbol `{}` refused: tier `{}` cannot be relabelled from source `{}`",
                occ.symbol,
                occ.tier,
                occ.source
            );
        }
        let row = json!({ "symbol": occ.symbol, "tier": occ.tier });
        if occ.tier == "scip" {
            scip.push(row);
        } else {
            lexical.push(row);
        }
    }

    let scip_count = scip.len();
    let lexical_count = lexical.len();
    Ok(json!({
        "schema": SCHEMA,
        "scip": scip,
        "lexical": lexical,
        "scip_count": scip_count,
        "lexical_count": lexical_count,
        "relabelled": false,
        "separated": true,
        "empty": occurrences.is_empty(),
    }))
}
