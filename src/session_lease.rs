//! Wave-6 MC-52 session-lease core: atomic fenced claims for a synced session.
//!
//! A session lease names one holder (`session`) at one `generation`,
//! claimed under one idempotency key (`idem_key`). [`claim`] is the
//! pure decision over a snapshot: the `current` lease (or none) and a
//! requested lease. No files, no network, no clock — the caller
//! applies the decision as a single compare-and-swap on the stored
//! lease, so the check and the grant cannot be interleaved.
//!
//! The rules, in order:
//!
//! * **Duplicate `idem_key` is already-applied.** A redelivered claim
//!   whose non-empty `idem_key` matches the current lease changes
//!   nothing; the current lease stands.
//! * **No current, or a newer generation, is granted.** A strictly
//!   higher generation fences the previous holder out: that holder's
//!   later claims arrive as stale and are refused by name.
//! * **Equal generation, different session, requires a fork.** Two
//!   sessions at one generation are concurrent continuations of the
//!   same point; neither silently wins, so the receipt says a fork is
//!   required and the current lease stands. The same session at the
//!   same generation is a renewal by the holder and is granted.
//! * **An older generation is stale and refused by name.** The receipt
//!   names both generations and both sessions.
//!
//! [`run`] is the JSON-shaped receipt entry point over [`claim`].

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-session-lease/1";

/// Outcome: the claim was granted (fencing any previous holder).
pub const OUTCOME_GRANTED: &str = "granted";
/// Outcome: equal generation held by another session; fork required.
pub const OUTCOME_FORK_REQUIRED: &str = "fork_required";
/// Outcome: the requested generation is behind the current one.
pub const OUTCOME_STALE_GENERATION: &str = "stale_generation";
/// Outcome: this `idem_key` was already applied; nothing changed.
pub const OUTCOME_ALREADY_APPLIED: &str = "already_applied";

/// One session lease claim: who holds the session, at which
/// generation, under which idempotency key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    /// The claiming session's id.
    pub session: String,
    /// The claimed generation; only a strictly newer one fences.
    pub generation: u64,
    /// Idempotency key: a redelivery under the same key is a duplicate.
    pub idem_key: String,
}

impl Lease {
    /// Build a lease from its three fields.
    pub fn new(session: impl Into<String>, generation: u64, idem_key: impl Into<String>) -> Self {
        Self {
            session: session.into(),
            generation,
            idem_key: idem_key.into(),
        }
    }

    /// Read a [`Lease`] from `{"session", "generation", "idem_key"}`.
    /// A missing, blank or wrongly typed field is an error by name;
    /// nothing defaults, because an unnamed claim cannot be fenced.
    pub fn from_value(value: &Value) -> Result<Self> {
        lease_from_value(value, "lease")
    }

    /// This lease as JSON, in `{"session", "generation", "idem_key"}`.
    pub fn to_value(&self) -> Value {
        json!({
            "session": self.session,
            "generation": self.generation,
            "idem_key": self.idem_key,
        })
    }
}

fn lease_from_value(value: &Value, label: &str) -> Result<Lease> {
    if !value.is_object() {
        return Err(anyhow!("{label} must be a JSON object"));
    }
    let session = value
        .get("session")
        .and_then(Value::as_str)
        .filter(|session| !session.trim().is_empty())
        .ok_or_else(|| anyhow!("{label}.session must be a non-empty string"))?
        .to_string();
    let generation = value
        .get("generation")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("{label}.generation must be a non-negative integer"))?;
    let idem_key = value
        .get("idem_key")
        .and_then(Value::as_str)
        .filter(|idem_key| !idem_key.trim().is_empty())
        .ok_or_else(|| anyhow!("{label}.idem_key must be a non-empty string"))?
        .to_string();
    Ok(Lease {
        session,
        generation,
        idem_key,
    })
}

/// Decide a lease claim against the current lease snapshot.
///
/// Pure and total over its inputs: the receipt names the outcome
/// (`granted`, `fork_required`, `stale_generation` or
/// `already_applied`), the requested and current leases, and the
/// lease left in effect. Field validation belongs to [`Lease::from_value`]
/// and [`run`]; `claim` compares the leases it is given as they stand,
/// with one exception — an empty `idem_key` never counts as a duplicate.
pub fn claim(current: Option<&Lease>, req: &Lease) -> Value {
    let (
        outcome,
        granted,
        fenced,
        fork_required,
        already_applied,
        stale_generation,
        reason,
        effective,
    ) = match current {
        Some(current) if !req.idem_key.is_empty() && current.idem_key == req.idem_key => (
            OUTCOME_ALREADY_APPLIED,
            false,
            false,
            false,
            true,
            false,
            format!(
                "already-applied: idem_key '{}' was already applied for session '{}' \
                         at generation {}; nothing changed",
                req.idem_key, current.session, current.generation
            ),
            current,
        ),
        None => (
            OUTCOME_GRANTED,
            true,
            false,
            false,
            false,
            false,
            format!(
                "granted: no current lease for session '{}' at generation {}",
                req.session, req.generation
            ),
            req,
        ),
        Some(current) if req.generation > current.generation => (
            OUTCOME_GRANTED,
            true,
            true,
            false,
            false,
            false,
            format!(
                "granted and fenced: generation {} supersedes current generation {} \
                     held by session '{}'",
                req.generation, current.generation, current.session
            ),
            req,
        ),
        Some(current) if req.generation == current.generation && req.session == current.session => {
            (
                OUTCOME_GRANTED,
                true,
                false,
                false,
                false,
                false,
                format!(
                    "granted: session '{}' renews its own lease at generation {}",
                    req.session, req.generation
                ),
                req,
            )
        }
        Some(current) if req.generation == current.generation => (
            OUTCOME_FORK_REQUIRED,
            false,
            false,
            true,
            false,
            false,
            format!(
                "fork-required: generation {} is already held by session '{}'; \
                     session '{}' must fork instead of taking the lease",
                req.generation, current.session, req.session
            ),
            current,
        ),
        Some(current) => (
            OUTCOME_STALE_GENERATION,
            false,
            false,
            false,
            false,
            true,
            format!(
                "stale-generation refused: generation {} from session '{}' is behind \
                     current generation {} held by session '{}'",
                req.generation, req.session, current.generation, current.session
            ),
            current,
        ),
    };
    let refused = outcome == OUTCOME_FORK_REQUIRED || outcome == OUTCOME_STALE_GENERATION;
    json!({
        "schema": SCHEMA,
        "action": "claim",
        "outcome": outcome,
        "status": outcome.to_string(),
        "reason_code": outcome,
        "reason": reason,
        "granted": granted,
        "fenced": fenced,
        "fork_required": fork_required,
        "already_applied": already_applied,
        "stale_generation": stale_generation,
        "refused": refused,
        "session": req.session,
        "generation": req.generation,
        "idem_key": req.idem_key,
        "requested": req.to_value(),
        "current": current.map(Lease::to_value),
        "current_session": current.map(|lease| lease.session.clone()),
        "current_generation": current.map(|lease| lease.generation),
        "current_idem_key": current.map(|lease| lease.idem_key.clone()),
        "fenced_session": current
            .filter(|_| fenced)
            .map(|lease| lease.session.clone()),
        "fenced_generation": current.filter(|_| fenced).map(|lease| lease.generation),
        "effective_lease": effective.to_value(),
        "lease": effective.to_value(),
    })
}

/// The requested action: `action` (or `op`), defaulting to `claim`.
/// A present but non-string or blank action is an error.
fn action_field(args: &Value) -> Result<String> {
    match args.get("action").or_else(|| args.get("op")) {
        None => Ok("claim".to_string()),
        Some(value) => {
            let action = value
                .as_str()
                .map(str::trim)
                .filter(|action| !action.is_empty())
                .ok_or_else(|| anyhow!("'action' must be a non-empty string"))?;
            Ok(action.to_string())
        }
    }
}

/// The current lease: absent or null means none; any other value must
/// parse as a lease or the claim is refused as malformed, never fenced.
fn current_field(args: &Value) -> Result<Option<Lease>> {
    match args.get("current") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => Ok(Some(lease_from_value(value, "current")?)),
    }
}

/// The requested lease: `req` (or `request`), or the flat
/// `session`/`generation`/`idem_key` fields on `args` itself.
fn req_field(args: &Value) -> Result<Lease> {
    match args
        .get("req")
        .filter(|value| !value.is_null())
        .or_else(|| args.get("request").filter(|value| !value.is_null()))
    {
        Some(value) => lease_from_value(value, "req"),
        None => lease_from_value(args, "req"),
    }
}

/// CLI-shaped entry point: decide one claim and return its receipt.
///
/// Accepted shape: `{"current": {…} | null, "req": {…}}`, with
/// `current` absent meaning no lease stands, `request` accepted for
/// `req`, and a flat lease on the top level accepted for `req`. The
/// receipt is exactly the [`claim`] receipt for the parsed leases.
/// Wrongly typed fields are an error by name; an unknown action is an
/// error naming the action accepted.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        return Err(anyhow!("'args' must be a JSON object"));
    }
    let action = action_field(args)?;
    if action != "claim" {
        return Err(anyhow!("unknown action '{action}': expected 'claim'"));
    }
    let current = current_field(args)?;
    let req = req_field(args)?;
    Ok(claim(current.as_ref(), &req))
}
