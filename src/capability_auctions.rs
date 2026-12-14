//! Wave-6 F23 — capability auctions.
//!
//! A capability auction is a pure, local decision: a set of bidders each name a
//! bidder name and a bid amount, and exactly one of them wins the capability.
//! [`bid`] is the single source of truth for that decision. The higher amount
//! wins; an equal amount is broken by the lexicographically smaller bidder
//! name, so the outcome never depends on declaration order. With no bids there
//! is no winner — the answer is `None`, never a fabricated name.
//!
//! No clock, no network, no model and no files are involved: the auction is a
//! deterministic fold over the caller's input. [`run`] is the CLI-shaped entry
//! point: it reads a `bids` array (either `[name, amount]` pairs or
//! `{name, amount}` objects) and returns a self-describing receipt so a caller
//! can replay and check the decision instead of trusting a bare name.
//!
//! This module is self-contained (only `anyhow` and `serde_json`) so it can be
//! included directly from `tests/capability_auctions.rs` via `#[path]` without
//! any crate wiring.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-capability-auctions/1";

/// Pick the winning bidder.
///
/// The highest amount wins. Ties are broken by the lexicographically smaller
/// bidder name, which makes the result independent of the order the bids were
/// declared in. Returns `None` for an empty auction; never guesses a winner.
pub fn bid(bids: &[(String, u64)]) -> Option<String> {
    bids.iter()
        .max_by(|(name_a, amount_a), (name_b, amount_b)| {
            // `max_by` selects the element the comparator calls greatest.
            // Compare amounts normally so the larger one wins; on a tie,
            // reverse the name comparison so the smaller name wins.
            amount_a.cmp(amount_b).then_with(|| name_b.cmp(name_a))
        })
        .map(|(name, _)| name.clone())
}

/// Decode one `[name, amount]` pair or one `{name, amount}` object.
fn parse_bid(value: &Value, index: usize) -> Result<(String, u64)> {
    match value {
        Value::Object(_) => {
            let name = value
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("bid {index} is missing a string 'name'"))?
                .to_owned();
            let amount = value
                .get("amount")
                .and_then(Value::as_u64)
                .ok_or_else(|| anyhow::anyhow!("bid {index} is missing an unsigned 'amount'"))?;
            Ok((name, amount))
        }
        Value::Array(pair) if pair.len() == 2 => {
            let name = pair[0]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("bid {index} has a non-string name"))?
                .to_owned();
            let amount = pair[1]
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("bid {index} has a non-integer amount"))?;
            Ok((name, amount))
        }
        _ => bail!("bid {index} must be an object with name/amount or a [name, amount] pair"),
    }
}

/// Run an auction and return its receipt.
///
/// `args` is either an object with a `bids` array or the array itself. Missing
/// or null `bids` is an empty auction; a malformed row is an error rather than
/// a silently skipped bid. The receipt names the winner (or null), the winning
/// amount, the number of bids considered, whether the top amount was tied, and
/// each bid with its `won` flag so the decision can be checked for honesty.
pub fn run(args: &Value) -> Result<Value> {
    let bids = match args.get("bids") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(index, item)| parse_bid(item, index))
            .collect::<Result<Vec<_>>>()?,
        Some(_) => bail!("`bids` must be an array"),
    };

    let winner = bid(&bids);
    let highest = bids.iter().map(|(_, amount)| *amount).max();
    let tied = highest.is_some_and(|amount| {
        bids.iter()
            .filter(|(_, candidate)| *candidate == amount)
            .count()
            > 1
    });

    let considered: Vec<Value> = bids
        .iter()
        .map(|(name, amount)| {
            json!({
                "name": name,
                "amount": amount,
                "won": winner.as_deref() == Some(name.as_str()),
            })
        })
        .collect();

    let explanation = match &winner {
        Some(name) => {
            let amount = highest.expect("a winner implies a highest amount");
            format!("'{name}' wins with bid {amount} out of {} bids", bids.len())
        }
        None => "no bids were submitted, so the auction has no winner".to_owned(),
    };

    Ok(json!({
        "schema": SCHEMA,
        "winner": winner,
        "amount": highest,
        "contenders": bids.len(),
        "tie": tied,
        "bids": considered,
        "explanation": explanation,
    }))
}
