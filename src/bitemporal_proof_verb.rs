//! `mn bitemporal-proof '<JSON>' --secret <SECRET>` — bi-temporal proof packs.
//!
//! The production entry point for [`crate::bitemporal_proof`]. One JSON
//! argument drives both directions: an assertion object
//! `{"valid_ms":…,"known_ms":…,"claim":"…"}` is sealed into a proof pack, and
//! a pack carrying a `tag` field is verified offline instead. The shared
//! secret comes from `--secret` or `$MEMNOTH_PROOF_SECRET` and is never
//! printed, echoed, or included in an error.

use anyhow::{Result, anyhow};
use clap::Args;
use serde_json::{Value as JsonValue, json};

use crate::bitemporal_proof::{Assertion, Value, from_json, pack, verify};

/// One `mn bitemporal-proof …` invocation.
#[derive(Debug, Clone, Args)]
pub struct BitemporalProofArgs {
    /// Assertion JSON to seal, or proof-pack JSON (with `tag`) to verify.
    /// Named `input`, not `json`: the global `--json` flag owns that id.
    #[arg(value_name = "JSON")]
    pub input: String,

    /// Shared secret for HMAC-SHA256. Falls back to `$MEMNOTH_PROOF_SECRET`.
    #[arg(long, value_name = "SECRET")]
    pub secret: Option<String>,
}

/// Seal an assertion, or verify a pack, from the one JSON argument.
///
/// A pack is recognised by its `tag` field: any other object must carry
/// `valid_ms` and `known_ms` as unsigned integers and `claim` as a string.
/// Verification returns `{"schema":…,"event":"verify","verified":…}` and
/// echoes nothing else, so an unauthenticated claim never rides along in the
/// answer as if it had been trusted.
pub fn run(args: &BitemporalProofArgs) -> Result<JsonValue> {
    let secret = args
        .secret
        .clone()
        .or_else(|| std::env::var("MEMNOTH_PROOF_SECRET").ok())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            anyhow!("--secret or $MEMNOTH_PROOF_SECRET is required to seal or verify a proof pack")
        })?;

    let received = from_json(&args.input)
        .ok_or_else(|| anyhow!("assertion JSON must be a single JSON object"))?;

    let Value::Obj(fields) = &received else {
        return Err(anyhow!("assertion JSON must be a JSON object"));
    };
    if fields.contains_key("tag") {
        let verified = verify(&received, &secret);
        return Ok(json!({
            "schema": crate::bitemporal_proof::SCHEMA,
            "event": "verify",
            "verified": verified,
        }));
    }

    let valid_ms = match fields.get("valid_ms") {
        Some(Value::Num(number)) => *number,
        _ => return Err(anyhow!("assertion.valid_ms must be an unsigned integer")),
    };
    let known_ms = match fields.get("known_ms") {
        Some(Value::Num(number)) => *number,
        _ => return Err(anyhow!("assertion.known_ms must be an unsigned integer")),
    };
    let claim = match fields.get("claim") {
        Some(Value::Str(text)) => text.clone(),
        _ => return Err(anyhow!("assertion.claim must be a string")),
    };

    let sealed = pack(
        &Assertion {
            valid_ms,
            known_ms,
            claim,
        },
        &secret,
    );
    serde_json::from_str(&sealed.to_json())
        .map_err(|error| anyhow!("serialise proof pack: {error}"))
}
