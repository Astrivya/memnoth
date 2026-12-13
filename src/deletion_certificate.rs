//! F62 — verifiable deletion certificates, checkable offline.
//!
//! A deletion claim is only worth as much as the proof that travels with it.
//! This module signs a small, self-contained statement: the subject whose data
//! was erased, when the erasure was certified, and every surface the erasure
//! covered. The signature is an HMAC-SHA256 over a canonical byte encoding of
//! exactly those fields, so a verifier needs only the certificate, the shared
//! secret, and a hash — no account, no network, no live service.
//!
//! Two rules keep the claim honest:
//!
//! * **Every surface is bound.** The surface list is inside the signed bytes,
//!   length-prefixed and counted. Dropping or adding a surface changes the
//!   digest, so a certificate cannot quietly claim a narrower erasure than the
//!   one that happened.
//! * **A failure is a `false`, not an exception.** A malformed signature, a
//!   wrong secret, or a changed field all fail verification the same way.
//!   There is no `unknown` shortcut that lets an unchecked certificate pass.
//!
//! The module is pure: no files, no network, no clock read inside [`verify`].
//! [`issue`] reads the wall clock once for `at_ms`; that instant is then part of
//! the signed bytes.
//!
//! Integration left to the parent task (this file does not edit those files):
//!   * `src/lib.rs`: `pub mod deletion_certificate;`
//!   * dispatch: `deletion_certificate::run(args)` with `args: &serde_json::Value`,
//!     then wrap the returned value in the usual JSON envelope.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-deletion-certificate/1";

/// Domain separator: the same subject and surfaces under another protocol must
/// never produce a signature this verifier accepts.
const DOMAIN: &[u8] = b"mn-deletion-certificate/1\0";

/// HMAC block size in bytes (SHA-256).
const BLOCK: usize = 64;

/// A signed statement that a subject's data was erased from named surfaces.
///
/// Every field is public because verification is the point: an auditor reads
/// the claim, recomputes the digest, and decides for themselves. `sig` is the
/// lowercase hex HMAC-SHA256 over the canonical bytes of the other three
/// fields; it is never part of the bytes it signs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Certificate {
    /// The erased subject (an opaque identifier, not personal data).
    pub subject: String,
    /// When the certificate was issued, in milliseconds since the epoch.
    pub at_ms: u64,
    /// Every surface the erasure covered, verbatim and unsigned-by-omission.
    pub surfaces: Vec<String>,
    /// Lowercase hex HMAC-SHA256 of the canonical bytes.
    pub sig: String,
}

impl Certificate {
    /// Read a certificate from JSON. Missing or wrongly typed fields are an
    /// error, not a default: a claim whose fields cannot be read must not be
    /// treated as verified.
    pub fn from_value(value: &Value) -> Result<Self> {
        let subject = value
            .get("subject")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("certificate.subject must be a string"))?
            .to_string();
        let at_ms = value
            .get("at_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("certificate.at_ms must be an unsigned integer"))?;
        let surfaces = value
            .get("surfaces")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("certificate.surfaces must be an array"))?
            .iter()
            .map(|row| {
                row.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| anyhow!("certificate.surfaces entries must be strings"))
            })
            .collect::<Result<Vec<_>>>()?;
        let sig = value
            .get("sig")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("certificate.sig must be a string"))?
            .to_string();
        Ok(Self {
            subject,
            at_ms,
            surfaces,
            sig,
        })
    }

    /// Serialize the certificate, signature included, into a JSON value.
    pub fn to_value(&self) -> Value {
        json!(self)
    }
}

/// Canonical bytes: domain separator, then subject, timestamp, surface count,
/// and each surface. Length prefixes make the encoding unambiguous, so no two
/// distinct claims hash to the same bytes.
fn canonical(cert: &Certificate) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(DOMAIN);
    push_field(&mut out, cert.subject.as_bytes());
    out.extend_from_slice(&cert.at_ms.to_be_bytes());
    out.extend_from_slice(&(cert.surfaces.len() as u64).to_be_bytes());
    for surface in &cert.surfaces {
        push_field(&mut out, surface.as_bytes());
    }
    out
}

/// An 8-byte big-endian length followed by the field bytes.
fn push_field(out: &mut Vec<u8>, field: &[u8]) {
    out.extend_from_slice(&(field.len() as u64).to_be_bytes());
    out.extend_from_slice(field);
}

/// HMAC-SHA256 over `message`, built from the `sha2` digest already in the CLI.
///
/// A secret longer than one block is first hashed, as RFC 2104 requires. Both
/// pads are derived from the same key bytes, so changing any secret byte
/// changes the tag.
fn hmac_sha256(secret: &[u8], message: &[u8]) -> [u8; 32] {
    let mut key = [0u8; BLOCK];
    if secret.len() > BLOCK {
        let hashed = Sha256::digest(secret);
        key[..32].copy_from_slice(&hashed);
    } else {
        key[..secret.len()].copy_from_slice(secret);
    }

    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for (index, (inner, outer)) in ipad.iter_mut().zip(opad.iter_mut()).enumerate() {
        *inner ^= key[index];
        *outer ^= key[index];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner);
    let digest = outer.finalize();

    let mut tag = [0u8; 32];
    tag.copy_from_slice(&digest);
    tag
}

/// Equal-length comparison that does not short-circuit on the first mismatch.
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Milliseconds since the epoch, read once at issuance.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Sign a claim about `subject` and every entry in `surfaces`.
///
/// The timestamp is taken here and then frozen into the signed bytes. Passing
/// the same arguments twice normally yields different certificates (different
/// `at_ms`), which is why a verifier must use the timestamp carried in the
/// certificate, not the current clock.
pub fn issue(subject: &str, surfaces: &[String], secret: impl AsRef<[u8]>) -> Certificate {
    let mut cert = Certificate {
        subject: subject.to_string(),
        at_ms: now_ms(),
        surfaces: surfaces.to_vec(),
        sig: String::new(),
    };
    cert.sig = hex::encode(hmac_sha256(secret.as_ref(), &canonical(&cert)));
    cert
}

/// Check a certificate against `secret`.
///
/// Recomputes the HMAC over the certificate's own fields and compares it to the
/// presented signature. Any malformed signature, wrong secret, or changed field
/// returns `false`.
pub fn verify(cert: &Certificate, secret: impl AsRef<[u8]>) -> bool {
    let Ok(presented) = hex::decode(&cert.sig) else {
        return false;
    };
    let expected = hmac_sha256(secret.as_ref(), &canonical(cert));
    constant_time_eq(&presented, &expected)
}

/// Read the surface list from an arguments object.
fn surfaces_from(args: &Value) -> Result<Vec<String>> {
    let rows = args
        .get("surfaces")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("'surfaces' must be an array of strings"))?;
    rows.iter()
        .map(|row| {
            row.as_str()
                .map(str::to_string)
                .ok_or_else(|| anyhow!("'surfaces' entries must be strings"))
        })
        .collect()
}

/// CLI-shaped entry point: issue or verify a deletion certificate from JSON.
///
/// Accepted shapes:
///   * `{"op":"issue","subject":"...","surfaces":[...],"secret":"..."}` — returns
///     the signed certificate in `certificate`.
///   * `{"op":"verify","certificate":{...},"secret":"..."}` — returns `ok` plus
///     the subject, timestamp and surfaces that were actually checked.
///
/// `op` defaults to `"issue"`. `secret` is required in both paths; a verifier
/// that has no shared secret cannot honestly claim a certificate is valid.
pub fn run(args: &Value) -> Result<Value> {
    let op = args.get("op").and_then(Value::as_str).unwrap_or("issue");
    let secret = args
        .get("secret")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'secret' string"))?;

    match op {
        "issue" => {
            let subject = args
                .get("subject")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("missing 'subject' string"))?;
            let surfaces = surfaces_from(args)?;
            let cert = issue(subject, &surfaces, secret.as_bytes());
            let mut value = json!({
                "schema": SCHEMA,
                "op": "issue",
                "ok": true,
                "certificate": cert,
            });
            // Echo the list at the top level too, so a caller can confirm the
            // surfaces without reaching into the nested certificate.
            value["surfaces"] = json!(surfaces);
            Ok(value)
        }
        "verify" => {
            let cert_value = args.get("certificate").unwrap_or(args);
            let cert = Certificate::from_value(cert_value)?;
            let ok = verify(&cert, secret.as_bytes());
            Ok(json!({
                "schema": SCHEMA,
                "op": "verify",
                "ok": ok,
                "subject": cert.subject,
                "at_ms": cert.at_ms,
                "surfaces": cert.surfaces,
            }))
        }
        other => Err(anyhow!("unknown deletion-certificate op '{other}'")),
    }
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json)
        .map_err(|err| anyhow!("invalid deletion-certificate arguments: {err}"))?;
    run(&args)
}
