//! Wave-6 F95 — the pack passport exit drill.
//!
//! A context pack issues a passport: the name of the pack plus the grants that
//! travel with it. When a session ends, the caller runs an **exit drill** with
//! a `cancelled` flag and gets a receipt naming the fate of every issued grant.
//!
//! A pack passport is all-or-nothing. Without a cancel every issued grant
//! survives; with a simulated cancel every issued grant is revoked. There is
//! no partial survival, so a cancelled drill can never leave a grant quietly
//! in force.
//!
//! Three honesty rules shape the receipt:
//!
//! * **Every grant is accounted for.** Each issued grant appears in exactly one
//!   of `surviving` or `revoked`, so
//!   `grant_count == surviving_count + revoked_count` always.
//! * **Revocation is stated, not omitted.** A revoked grant is still named in
//!   the receipt, with a reason code and a human reason. Nothing is dropped in
//!   silence.
//! * **Zero survivors is explicit.** A cancelled drill reports `surviving: []`
//!   beside the full `revoked` list and a reason that says none survive; an
//!   empty list alone would read as "nothing was granted".
//!
//! This module is self-contained (only `anyhow` and `serde_json`) so it can be
//! included directly from a test with `#[path]` before it is wired into
//! `lib.rs`.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Receipt schema tag written into every document this module emits.
pub const SCHEMA: &str = "mn-pack-passport/1";

/// Stable reason code for a normal exit: the issued grants survive intact.
pub const REASON_ISSUED_SURVIVES: &str = "issued_grants_survive";
/// Stable reason code for a simulated cancel: every issued grant is revoked.
pub const REASON_CANCEL_REVOKES_ALL: &str = "cancel_revokes_all";

/// The passport a pack issued: its name and the grants it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passport {
    /// Name of the pack this passport was issued for.
    pub pack: String,
    /// Grants issued with the passport, in issuance order.
    pub grants: Vec<String>,
}

impl Passport {
    /// Read a [`Passport`] from a JSON object with `pack` and `grants` fields.
    /// Missing or wrongly typed fields are an error, not a default: a passport
    /// whose grants are unknown must not be treated as an empty one.
    pub fn from_value(value: &Value) -> Result<Self> {
        let pack = value
            .get("pack")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("passport.pack must be a string"))?
            .to_string();
        let rows = value
            .get("grants")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("passport.grants must be an array of strings"))?;
        let mut grants = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            grants.push(
                row.as_str()
                    .ok_or_else(|| anyhow!("passport.grants[{index}] must be a string"))?
                    .to_string(),
            );
        }
        Ok(Self { pack, grants })
    }
}

/// Run the exit drill for `p` with the simulated `cancelled` flag.
///
/// A cancelled drill puts every issued grant in `revoked` and leaves
/// `surviving` empty; an ordinary exit does the reverse. The receipt always
/// names the pack, the flag, both lists, their counts, and a reason, so the
/// outcome can be audited without re-running the drill.
pub fn exit_drill(p: &Passport, cancelled: bool) -> Value {
    let (status, reason_code, surviving, revoked, reason) = if cancelled {
        (
            "cancelled",
            REASON_CANCEL_REVOKES_ALL,
            Vec::new(),
            p.grants.clone(),
            format!(
                "pack '{}' cancelled: all {} issued grant(s) revoked, none survive",
                p.pack,
                p.grants.len()
            ),
        )
    } else {
        (
            "issued",
            REASON_ISSUED_SURVIVES,
            p.grants.clone(),
            Vec::new(),
            format!(
                "pack '{}' exited without cancel: all {} issued grant(s) survive",
                p.pack,
                p.grants.len()
            ),
        )
    };
    let grant_count = p.grants.len();
    let surviving_count = surviving.len();
    let revoked_count = revoked.len();
    json!({
        "schema": SCHEMA,
        "event": "exit_drill",
        "pack": p.pack,
        "cancelled": cancelled,
        "status": status,
        "reason_code": reason_code,
        "reason": reason,
        "grant_count": grant_count,
        "surviving_count": surviving_count,
        "revoked_count": revoked_count,
        "surviving": surviving,
        "revoked": revoked,
    })
}

/// CLI-shaped entry point: read a passport and the `cancelled` flag from a JSON
/// object, then return the exit-drill receipt.
///
/// Accepted shapes are a nested
/// `{"passport": {"pack": "…", "grants": [...]}, "cancelled": true}` or the
/// same fields flat at the top level. `cancelled` may also live inside the
/// nested passport. An absent flag means a normal exit; a present flag must be
/// a boolean, never a string that could be read as truthy.
pub fn run(args: &Value) -> Result<Value> {
    let passport_value = args.get("passport").unwrap_or(args);
    let passport = Passport::from_value(passport_value)?;
    let cancelled = match args
        .get("cancelled")
        .or_else(|| passport_value.get("cancelled"))
    {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err(anyhow!("cancelled must be a boolean")),
    };
    Ok(exit_drill(&passport, cancelled))
}
