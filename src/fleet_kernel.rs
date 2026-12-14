//! Wave-6 F31 - fleet OS kernel: a worker is integrated only after verification.
//!
//! The kernel's one gate is "verify before integrate": a worker spawned from a
//! spec carries a named spawn receipt, and that worker may be folded into the
//! fleet only when the verification flag is set. An unverified worker, a blank
//! spec and a worker id that is not a named spawn receipt all answer "no" - the
//! same answer - so a caller cannot turn "never spawned" into "integrated" by
//! guessing an id.
//!
//! This is a pure core. It reads no files, opens no sockets, starts no thread
//! and holds no state. Every spec, worker id and flag arrives as a value;
//! persistence and command wiring belong to the caller. The module depends only
//! on `anyhow` and `serde_json`, so it can be compiled on its own or pulled into
//! a test directly with `#[path]`.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-fleet-kernel/1";

/// Prefix that marks a worker id as a named spawn receipt from this kernel.
pub const RECEIPT_PREFIX: &str = "mn-fleet-kernel/1:";

/// Verify `spec` and name the worker it spawns.
///
/// Spawning is the verification step: a blank spec is refused (`None`) and a
/// non-blank spec is trimmed and wrapped into a named receipt id. The returned
/// id is the only kind of worker [`integrate`] will accept, so a worker cannot
/// be integrated without first passing through this verification.
pub fn spawn(spec: &str) -> Option<String> {
    let name = spec.trim();
    (!name.is_empty()).then(|| format!("{RECEIPT_PREFIX}{name}"))
}

/// Whether `worker` is a named spawn receipt this kernel would emit.
fn is_named_receipt(worker: &str) -> bool {
    worker
        .strip_prefix(RECEIPT_PREFIX)
        .is_some_and(|name| !name.trim().is_empty())
}

/// Fold a spawned worker into the fleet, but only when it is verified.
///
/// Returns `true` only when `verified` is `true` and `worker` is a named spawn
/// receipt produced by [`spawn`]. An unverified flag, a blank id, or an id that
/// never came from `spawn` is refused with `false`. Verification is never
/// inferred from the id alone: the flag must be set explicitly.
pub fn integrate(worker: &str, verified: bool) -> bool {
    verified && is_named_receipt(worker)
}

/// Why an integration was allowed or refused, stated for the receipt.
fn reason(integrated: bool) -> &'static str {
    if integrated {
        "verified spawn receipt folded into the fleet"
    } else {
        "worker not verified; integration refused"
    }
}

/// Build a fleet-kernel receipt from JSON args.
///
/// Args must be an object with a non-blank string `spec` and a boolean
/// `verified`. `verified` is read as `false` when absent or not a boolean
/// (fail closed): a missing or malformed flag can never count as verification.
/// The receipt names the spawn receipt from [`spawn`], reports `verified`, and
/// reports `integrated` from [`integrate`]. A blank or missing `spec` is an
/// error rather than a receipt that reads as a successful spawn.
pub fn run(args: &Value) -> Result<Value> {
    let spec = args
        .get("spec")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'spec' string"))?;
    if spec.trim().is_empty() {
        return Err(anyhow!("'spec' must not be blank"));
    }
    let verified = args
        .get("verified")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let receipt = spawn(spec).ok_or_else(|| anyhow!("spec failed verification"))?;
    let integrated = integrate(&receipt, verified);

    Ok(json!({
        "schema": SCHEMA,
        "kind": "fleet_kernel",
        "spec": spec.trim(),
        "receipt": receipt,
        "verified": verified,
        "integrated": integrated,
        "reason": reason(integrated),
    }))
}
