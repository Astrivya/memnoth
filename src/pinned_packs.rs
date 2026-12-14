//! Wave-6 HA-48 — pinned context packs core: pinned packs with trim receipts.
//!
//! A pack is offered for publication as two lists: `items`, the entries
//! kept in the pinned output, and `trimmed`, the entries cut from it. The
//! cut is never silent: every trimmed entry is listed in the receipt with
//! reason `"trimmed"`, so a reader can see exactly what a pinned pack left
//! out and why.
//!
//! Pinned output requires a non-blank `pin`. A blank pin is refused:
//! nothing is published as pinned, `ok` is `false`, and the attempted
//! items are counted as unpublished rather than quietly dropped or quietly
//! passed off as pinned.
//!
//! Counts are exit-drill compatible and reconcile by construction on any
//! publish that is not refused: `offered == published + trimmed`, where
//! `offered` is every entry the pack was offered with. The receipt carries
//! the counts flat (`offered_count`, `published_count`, `trimmed_count`)
//! and nested under `counts`, and `reconciled` is that equation evaluated
//! on the emitted numbers rather than asserted.
//!
//! An empty pack is honest: with a valid pin and nothing offered, the
//! status is `"empty"`, every count is zero, and nothing claims to have
//! been published.
//!
//! This module is self-contained (`anyhow`/`serde_json` only) so it can be
//! included by path from `tests/pinned_packs.rs` before any CLI wiring
//! lands. The parent owns the `pub mod pinned_packs;` line in `src/lib.rs`.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Receipt schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-pinned-packs/1";

/// One pinned context pack: the entries kept, and the entries trimmed.
///
/// `items` are published in the pinned output when `pin` is non-blank.
/// `trimmed` are cut on purpose; [`publish`] always names them with reason
/// `"trimmed"` instead of dropping them silently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pack {
    /// Pin identifying the pinned output. Blank (empty or whitespace only)
    /// refuses publication.
    pub pin: String,
    /// Entries kept in the pinned output.
    pub items: Vec<String>,
    /// Entries cut from the pack. Always listed in the receipt.
    pub trimmed: Vec<String>,
}

/// Build the publish receipt for `pack`.
///
/// Pinned output requires a non-blank pin: with a blank pin the receipt is
/// `refused` (`ok: false`, `blocked: true`), `published_items` is empty,
/// and the attempted items surface as `unpublished_count` so the refusal
/// withholds output without hiding what was offered. With a valid pin the
/// receipt is `pinned`, or `empty` when nothing was offered at all.
///
/// Trimmed entries are always listed, each as `{"item": ..., "reason":
/// "trimmed"}`. Counts reconcile as `offered == published + trimmed` on
/// every non-refused receipt; `reconciled` reports that equation on the
/// emitted numbers.
pub fn publish(pack: &Pack) -> Value {
    let pin = pack.pin.trim().to_owned();
    let pinned = !pin.is_empty();
    let offered_count = pack.items.len() + pack.trimmed.len();
    let published_items: Vec<&str> = if pinned {
        pack.items.iter().map(String::as_str).collect()
    } else {
        Vec::new()
    };
    let published_count = published_items.len();
    let trimmed_count = pack.trimmed.len();
    let unpublished_count = offered_count - published_count - trimmed_count;
    let reconciled = offered_count == published_count + trimmed_count;
    let empty = offered_count == 0;

    let (status, ok, reason, detail): (&str, bool, Option<&str>, &str) = if !pinned {
        (
            "refused",
            false,
            Some("blank pin refused"),
            "pinned output requires a non-blank pin; nothing was published as pinned",
        )
    } else if empty {
        (
            "empty",
            true,
            Some("empty pack"),
            "a valid pin was offered with no items and no trimmed entries",
        )
    } else {
        (
            "pinned",
            true,
            None,
            "pinned output published; every trimmed entry is named with reason 'trimmed'",
        )
    };

    let trimmed_detail: Vec<Value> = pack
        .trimmed
        .iter()
        .map(|item| json!({ "item": item, "reason": "trimmed" }))
        .collect();

    json!({
        "schema": SCHEMA,
        "status": status,
        "verdict": status,
        "ok": ok,
        "pinned": pinned,
        "refused": !pinned,
        "blocked": !pinned,
        "empty": empty,
        "pin": pin,
        "reason": reason,
        "detail": detail,
        "offered_count": offered_count,
        "published_count": published_count,
        "trimmed_count": trimmed_count,
        "unpublished_count": unpublished_count,
        "reconciled": reconciled,
        "counts": {
            "offered": offered_count,
            "published": published_count,
            "trimmed": trimmed_count,
            "unpublished": unpublished_count,
        },
        "items": pack.items,
        "published_items": published_items,
        "trimmed_items": pack.trimmed,
        "trimmed": trimmed_detail,
    })
}

/// CLI-shaped entry point: read a JSON object with `pin`, `items`, and
/// `trimmed`, and return the [`publish`] receipt.
///
/// A missing `pin` or a present field of the wrong shape is an error,
/// never a silently skipped entry. A present but blank pin is well-formed
/// input and yields the refused receipt (`ok: false`), not an error.
/// Absent `items`/`trimmed` mean empty lists.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("a pinned-pack call needs a JSON object");
    }
    let pin = match args.get("pin") {
        Some(Value::String(text)) => text.clone(),
        Some(_) => bail!("`pin` must be a string"),
        None => return Err(anyhow!("`pin` is required for this call")),
    };
    let items = string_list(args, "items")?;
    let trimmed = string_list(args, "trimmed")?;
    Ok(publish(&Pack {
        pin,
        items,
        trimmed,
    }))
}

/// A string-list field: absent means empty, present must be an array of
/// strings. A non-string entry is an error rather than a silent drop.
fn string_list(args: &Value, key: &str) -> Result<Vec<String>> {
    match args.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(rows)) => {
            let mut out = Vec::with_capacity(rows.len());
            for row in rows {
                match row.as_str() {
                    Some(text) => out.push(text.to_string()),
                    None => bail!("`{key}` entries must be strings"),
                }
            }
            Ok(out)
        }
        Some(_) => bail!("`{key}` must be an array of strings"),
    }
}
