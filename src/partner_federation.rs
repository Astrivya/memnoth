//! Wave-6 F49 partner-federated memory: bilateral disclosure under a signed agreement.
//!
//! Memory crosses to a partner only under an [`Agreement`] both sides can name:
//! a signed, unrevoked agreement admits exactly the scopes it lists, and nothing
//! else. [`admit`] is the whole gate and it is fail-closed — an unsigned
//! agreement, a revoked agreement and an unlisted scope all answer `false`.
//!
//! Signing and revoking are clean, named transitions on the agreement itself:
//!
//! * [`sign`] records the partner and marks the agreement signed. A blank
//!   partner signs nothing.
//! * [`revoke`] clears the signature and marks the agreement revoked. Revoke is
//!   terminal for that [`Agreement`]: it refuses every scope from then on, and a
//!   later [`sign`] on the same value does not bring it back — re-federation is a
//!   new agreement, not a resurrection of the revoked one. The partner and scope
//!   lists stay on the record so a refusal can still name who was refused.
//!
//! [`run`] renders one admission decision as a `mn-partner-federation/1`
//! receipt. The module is pure — no files, no network, no clock — and depends
//! only on `anyhow` and `serde_json`, so it compiles standalone or by `#[path]`
//! from a test before it is wired into `lib.rs`.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag for the receipt this module writes.
pub const SCHEMA: &str = "mn-partner-federation/1";

/// Stable reason code when a signed, unrevoked agreement lists the scope.
pub const REASON_ADMITTED: &str = "admitted";
/// Stable reason code when the agreement was never signed.
pub const REASON_UNSIGNED: &str = "unsigned";
/// Stable reason code when the agreement has been revoked.
pub const REASON_REVOKED: &str = "revoked";
/// Stable reason code when the scope is not listed in the agreement.
pub const REASON_OUT_OF_SCOPE: &str = "out_of_scope";

/// One bilateral partner agreement: who it is with, whether it is signed and
/// unrevoked, and the scopes disclosure is allowed under it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Agreement {
    /// The partner this agreement is with. Set by [`sign`]; kept after a revoke
    /// so receipts can name the refused partner.
    pub partner: String,
    /// Whether the agreement has been signed. Revoking clears this.
    pub signed: bool,
    /// Whether the agreement has been revoked. Once `true` it stays `true` for
    /// this value: a revoked agreement admits nothing, ever.
    pub revoked: bool,
    /// The scopes disclosure is allowed for. Matching is exact.
    pub scopes: Vec<String>,
}

impl Agreement {
    /// A fresh unsigned, unrevoked agreement for `partner` and `scopes`.
    pub fn new(partner: impl Into<String>, scopes: Vec<String>) -> Self {
        Self {
            partner: partner.into(),
            signed: false,
            revoked: false,
            scopes,
        }
    }

    /// Read an agreement from a JSON object. Absent fields fail closed: an
    /// unread `signed` is unsigned and unread `scopes` are empty, so a malformed
    /// record can never widen into an admission.
    pub fn from_value(value: &Value) -> Result<Self> {
        let partner = match value.get("partner") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(partner)) => partner.clone(),
            Some(_) => bail!("agreement.partner must be a string"),
        };
        let signed = value
            .get("signed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let revoked = value
            .get("revoked")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let scopes = match value.get("scopes") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(entries)) => entries
                .iter()
                .map(|entry| {
                    entry
                        .as_str()
                        .map(str::to_string)
                        .ok_or_else(|| anyhow!("agreement.scopes must all be strings"))
                })
                .collect::<Result<Vec<String>>>()?,
            Some(_) => bail!("agreement.scopes must be an array of strings"),
        };
        Ok(Self {
            partner,
            signed,
            revoked,
            scopes,
        })
    }
}

/// Sign `a` for `partner`: record the partner and mark the agreement signed.
///
/// A blank partner signs nothing, and a revoked agreement stays revoked — this
/// is a no-op on a revoked value rather than a way back in. Scopes are the
/// caller's to set; signing never widens them.
pub fn sign(a: &mut Agreement, partner: &str) {
    if a.revoked || partner.trim().is_empty() {
        return;
    }
    a.partner = partner.to_string();
    a.signed = true;
}

/// Revoke `a`, cleanly and permanently for this value: the signature is cleared
/// and the agreement is marked revoked, so [`admit`] refuses every scope from
/// here on. Idempotent. Partner and scopes are retained for audit.
pub fn revoke(a: &mut Agreement) {
    a.revoked = true;
    a.signed = false;
}

/// Whether `a` admits disclosure for `scope`.
///
/// Pure and fail-closed: `true` only when the agreement is signed, not revoked
/// and lists `scope` exactly. Unsigned, revoked and out-of-scope are the same
/// `false`, so a caller cannot probe which wall it hit except through the
/// receipt's reason code.
pub fn admit(a: &Agreement, scope: &str) -> bool {
    a.signed && !a.revoked && a.scopes.iter().any(|listed| listed == scope)
}

/// The stable reason code for one admission decision. Revocation outranks the
/// rest: a revoked agreement reports `revoked` even though revoking also
/// cleared the signature.
fn reason_code(a: &Agreement, scope: &str) -> &'static str {
    if a.revoked {
        REASON_REVOKED
    } else if !a.signed {
        REASON_UNSIGNED
    } else if !a.scopes.iter().any(|listed| listed == scope) {
        REASON_OUT_OF_SCOPE
    } else {
        REASON_ADMITTED
    }
}

/// A human-readable reason for the receipt; never empty.
fn reason_text(a: &Agreement, scope: &str, code: &str) -> String {
    match code {
        REASON_ADMITTED => format!(
            "partner '{}' is admitted for scope '{scope}' under a signed agreement",
            a.partner
        ),
        REASON_REVOKED => format!(
            "partner '{}' agreement is revoked; scope '{scope}' refused",
            a.partner
        ),
        REASON_UNSIGNED => format!(
            "partner '{}' agreement is not signed; scope '{scope}' refused",
            a.partner
        ),
        _ => format!(
            "scope '{scope}' is not listed in the agreement with partner '{}'",
            a.partner
        ),
    }
}

/// CLI-shaped entry point: read an agreement and a requested scope from a JSON
/// object, decide admission, and return the receipt.
///
/// Accepted shape is flat — `partner`, `signed`, `revoked`, `scopes` and the
/// requested `scope` — or the agreement fields nested under `agreement`. An
/// optional `action` of `sign` or `revoke` applies that transition to a copy
/// first, so the receipt reports the agreement as it stands after the call;
/// the default `check` changes nothing. Missing booleans read as `false`:
/// absent agreement state never admits.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("a partner-federation call needs a JSON object");
    }
    let mut agreement = Agreement::from_value(args.get("agreement").unwrap_or(args))?;
    let scope = args.get("scope").and_then(Value::as_str).unwrap_or("");
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("check");
    match action {
        "check" | "admit" => {}
        "sign" => {
            let partner = agreement.partner.clone();
            sign(&mut agreement, &partner);
        }
        "revoke" => revoke(&mut agreement),
        other => bail!("unknown partner-federation action `{other}`"),
    }
    let admitted = admit(&agreement, scope);
    let code = reason_code(&agreement, scope);
    Ok(json!({
        "schema": SCHEMA,
        "action": action,
        "partner": agreement.partner,
        "signed": agreement.signed,
        "revoked": agreement.revoked,
        "scopes": agreement.scopes,
        "scope": scope,
        "admitted": admitted,
        "status": if admitted { "admitted" } else { "refused" },
        "reason_code": code,
        "reason": reason_text(&agreement, scope, code),
    }))
}
