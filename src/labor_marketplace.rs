//! Wave-6 F32 — agent labor marketplace kernel: escrow and dispute core only.
//!
//! This is the kernel, not a marketplace. It holds no listings beyond the one
//! handed to [`settle`], discovers no workers, matches no offers, keeps no
//! custody and moves no money. It answers one question with a receipt a caller
//! can replay: given a listing whose escrow is already funded, may that escrow
//! be released?
//!
//! The gate is delivered-and-undisputed. A listing that is delivered and not
//! disputed pays its escrow out. A disputed listing is held in escrow and is
//! never auto-paid, however the delivery flag reads: only a caller resolving
//! the dispute may release it, and this kernel has no such path. A listing
//! that funded no escrow is refused outright — the lane is killed and the
//! receipt names the reason, so a zero-funded listing can never read as a
//! settled one.
//!
//! This is a pure core. It reads no files, opens no sockets, starts no thread
//! and holds no state. Every listing, delivery flag and dispute flag arrives
//! as a value; persistence, custody and command wiring belong to the caller.
//! The module depends only on `anyhow` and `serde_json`, so it can be compiled
//! on its own or pulled into a test directly with `#[path]`.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-labor-marketplace/1";

/// One listing already funded into escrow.
///
/// `escrow_micros` is the amount held for this listing, in micros. A listing
/// with zero escrow funded nothing, so [`settle`] refuses it rather than
/// paying out nothing and calling the lane settled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub id: String,
    pub escrow_micros: u64,
}

/// Settle one listing and return its receipt.
///
/// * Delivered and undisputed: the escrow is paid out (`status: "paid"`).
/// * Disputed, whatever the delivery flag: the escrow stays held
///   (`status: "held_in_escrow"`) and is never auto-paid.
/// * Not delivered: held in escrow, on the same terms as a dispute.
/// * Zero escrow (or a blank id): refused (`status: "refused"`), the lane is
///   killed, and the receipt names the reason instead of a payout.
///
/// `settle` moves nothing itself; it reports the decision as JSON so a caller
/// can act on it and a reviewer can replay it exactly.
pub fn settle(l: &Listing, delivered: bool, disputed: bool) -> Value {
    let (status, paid, held, lane_killed, payout_micros, held_micros, reason) =
        if l.id.trim().is_empty() {
            (
                "refused",
                false,
                false,
                true,
                0,
                0,
                "refused: blank listing id; fee refusal kills lane",
            )
        } else if l.escrow_micros == 0 {
            (
                "refused",
                false,
                false,
                true,
                0,
                0,
                "refused: zero escrow_micros funded; fee refusal kills lane",
            )
        } else if disputed {
            (
                "held_in_escrow",
                false,
                true,
                false,
                0,
                l.escrow_micros,
                "disputed; funds held in escrow and never auto-paid",
            )
        } else if delivered {
            (
                "paid",
                true,
                false,
                false,
                l.escrow_micros,
                0,
                "delivered and undisputed; escrow released",
            )
        } else {
            (
                "held_in_escrow",
                false,
                true,
                false,
                0,
                l.escrow_micros,
                "not delivered; funds held in escrow",
            )
        };

    json!({
        "schema": SCHEMA,
        "kind": "labor_marketplace",
        "id": l.id,
        "listing_id": l.id,
        "escrow_micros": l.escrow_micros,
        "delivered": delivered,
        "disputed": disputed,
        "status": status,
        "outcome": status,
        "paid": paid,
        "held_in_escrow": held,
        "refused": status == "refused",
        "lane_killed": lane_killed,
        "payout_micros": payout_micros,
        "held_micros": held_micros,
        "reason": reason,
    })
}

/// Read a listing id from `id` or `listing_id`.
fn listing_id(args: &Value) -> Option<&str> {
    args.get("id")
        .or_else(|| args.get("listing_id"))
        .and_then(Value::as_str)
}

/// Build a [`Listing`] from JSON args.
///
/// Accepts a flat object (`{"id": …, "escrow_micros": …}`) or a nested one
/// (`{"listing": {"id": …, "escrow_micros": …}}`). A missing or blank id and a
/// missing escrow amount are errors: they are malformed input, not a listing
/// that funded nothing. A present zero escrow is not an error here — it built
/// a real listing, and [`settle`] is the one that refuses it by name.
fn parse_listing(args: &Value) -> Result<Listing> {
    let nested = args.get("listing");
    let id = nested
        .and_then(listing_id)
        .or_else(|| listing_id(args))
        .ok_or_else(|| anyhow!("missing 'id' string"))?
        .trim()
        .to_owned();
    if id.is_empty() {
        return Err(anyhow!("'id' must not be blank"));
    }
    let escrow_micros = nested
        .and_then(|listing| listing.get("escrow_micros"))
        .or_else(|| args.get("escrow_micros"))
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing 'escrow_micros' unsigned integer"))?;
    Ok(Listing { id, escrow_micros })
}

/// Settle a listing described by JSON args and return its receipt.
///
/// Args is an object with a listing (`id`/`escrow_micros`, flat or under
/// `listing`) and boolean `delivered` / `disputed` flags. The flags are read
/// as `false` when absent or not booleans (fail closed): a missing delivery
/// flag is not delivery, so the escrow is held rather than paid. A malformed
/// listing — no id, a blank id, or no escrow amount — is an error rather than
/// a receipt that reads as a settlement. A zero escrow, by contrast, is a
/// well-formed listing and produces the refused receipt from [`settle`].
pub fn run(args: &Value) -> Result<Value> {
    let listing = parse_listing(args)?;
    let delivered = args
        .get("delivered")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let disputed = args
        .get("disputed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(settle(&listing, delivered, disputed))
}
