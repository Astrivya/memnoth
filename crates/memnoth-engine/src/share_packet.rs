//! Shareable proof packets (`mn-share/1`).
//!
//! A share packet is a canonical-JSON record of one already-redacted payload
//! (for example an impact answer or a session receipt), bound to the source
//! receipt hashes it derived from and to the audience-trim accounting that
//! produced it. The packet is pure data: minting, serialising, parsing and
//! verifying need no vault, no network and no account, so a recipient can
//! check a packet offline (spec §5.3 in the shareable-receipt research).
//!
//! Integrity is a SHA-256 content hash over the canonical form of every
//! field except `content_hash` itself. That is tamper evidence only: anyone
//! can recompute the hash, so a content hash alone never proves a trusted
//! party endorsed these bytes. This module also carries caller-supplied
//! signing types ([`SignatureEnvelope`], [`sign_packet`],
//! [`verify_signature`]): the envelope travels *alongside* a packet and
//! never changes its bytes or hash, and this crate holds **no signing
//! keys** — the caller supplies the actual signing/verifying operations as
//! closures. An unsigned packet verifies as [`SigVerdict::Unsigned`], so
//! packets minted before signing existed stay valid, merely unendorsed.
//! With a real signature check behind the verifier closure, a `Valid`
//! verdict proves the holder of `key_id` endorsed these bytes; a
//! content-hash-only pass proves only "these bytes are internally
//! unchanged". Named-human approval and the claims/evidence/as-of
//! envelope fields still land in later slices.
//!
//! The caller supplies an already-redacted payload. As defence in depth,
//! [`build_share_packet`] and [`SharePacket::verify`] also reject payloads
//! containing secret-shaped strings (see [`secret_class_in_text`]). That
//! denylist is a narrow tripwire, not proof a payload is secret-free: the
//! redaction step before minting stays accountable for what leaves.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Wire format identifier carried by every share packet.
pub const SHARE_PACKET_FORMAT: &str = "mn-share/1";

/// The kind of receipt a share packet certifies.
///
/// Canonical wire names are the short forms (`impact`, `session`, …); the
/// long artifact names from the spec's type table (`impact-receipt`, …) are
/// accepted as aliases when parsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SharePacketKind {
    /// A code-graph impact answer (`impact-receipt`).
    #[serde(rename = "impact", alias = "impact-receipt")]
    Impact,
    /// A session receipt with injected/skipped accounting (`session-receipt`).
    #[serde(rename = "session", alias = "session-receipt")]
    Session,
    /// Proof that a superseded or deleted fact is no longer retrieved
    /// (`forget-certificate`).
    #[serde(rename = "forget", alias = "forget-certificate")]
    Forget,
    /// An approved digest edition (`digest-edition`).
    #[serde(rename = "digest", alias = "digest-edition")]
    Digest,
    /// A handoff brief for a human or a second host (`handoff-brief`).
    #[serde(rename = "handoff", alias = "handoff-brief")]
    Handoff,
    /// An export/restore/purge rehearsal record (`exit-rehearsal`).
    #[serde(rename = "exit", alias = "exit-rehearsal")]
    Exit,
}

impl SharePacketKind {
    /// The canonical wire name of this kind.
    pub fn as_str(&self) -> &'static str {
        match self {
            SharePacketKind::Impact => "impact",
            SharePacketKind::Session => "session",
            SharePacketKind::Forget => "forget",
            SharePacketKind::Digest => "digest",
            SharePacketKind::Handoff => "handoff",
            SharePacketKind::Exit => "exit",
        }
    }
}

impl fmt::Display for SharePacketKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SharePacketKind {
    type Err = SharePacketError;

    fn from_str(input: &str) -> Result<Self, SharePacketError> {
        match input {
            "impact" | "impact-receipt" => Ok(SharePacketKind::Impact),
            "session" | "session-receipt" => Ok(SharePacketKind::Session),
            "forget" | "forget-certificate" => Ok(SharePacketKind::Forget),
            "digest" | "digest-edition" => Ok(SharePacketKind::Digest),
            "handoff" | "handoff-brief" => Ok(SharePacketKind::Handoff),
            "exit" | "exit-rehearsal" => Ok(SharePacketKind::Exit),
            other => Err(SharePacketError::UnknownKind(other.to_string())),
        }
    }
}

/// Audience-trim accounting for a packet: of the items offered to the
/// collection step, how many survived into the packet (`shown`) and how
/// many the audience trim withheld (`skipped`).
///
/// The invariant is `offered == shown + skipped`. A packet whose counts do
/// not balance is invalid even when its content hash is self-consistent:
/// withholding must be provable, never silently dropped (spec §5.1/§11 T15
/// shape, narrowed to the shown/skipped split this slice mints with).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareAccounting {
    /// Total items offered before the audience trim.
    pub offered: u64,
    /// Items kept in the packet after the trim.
    pub shown: u64,
    /// Items withheld by the trim.
    pub skipped: u64,
}

impl ShareAccounting {
    /// Build accounting, refusing counts that do not balance.
    pub fn try_new(offered: u64, shown: u64, skipped: u64) -> Result<Self, SharePacketError> {
        let accounting = ShareAccounting {
            offered,
            shown,
            skipped,
        };
        if accounting.is_balanced() {
            Ok(accounting)
        } else {
            Err(SharePacketError::AccountingMismatch {
                offered,
                shown,
                skipped,
            })
        }
    }

    /// Whether `offered == shown + skipped` (overflow counts as unbalanced).
    pub fn is_balanced(&self) -> bool {
        self.shown
            .checked_add(self.skipped)
            .is_some_and(|total| total == self.offered)
    }
}

/// Why a share packet operation failed. Secret-shaped hits name only the
/// matched class, never the matched text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SharePacketError {
    /// The `format` field is not [`SHARE_PACKET_FORMAT`].
    UnsupportedFormat(String),
    /// The kind string does not name a [`SharePacketKind`].
    UnknownKind(String),
    /// `offered != shown + skipped`.
    AccountingMismatch {
        /// Total offered.
        offered: u64,
        /// Shown after the trim.
        shown: u64,
        /// Withheld by the trim.
        skipped: u64,
    },
    /// A source receipt hash entry was empty.
    EmptySourceReceiptHash,
    /// The payload contains a secret-shaped string of this class.
    SecretShaped {
        /// Denylist class name (never the matched text).
        class: &'static str,
    },
    /// The stored content hash differs from the recomputed hash.
    HashMismatch {
        /// Hash stored in the packet.
        stored: String,
        /// Hash recomputed from the packet's other fields.
        recomputed: String,
    },
    /// The input was not a parseable share packet JSON document.
    InvalidJson(String),
    /// The signer closure returned no signature (key unavailable or refused).
    SigningFailed,
    /// The signer closure returned an empty or non-hex signature. The
    /// returned text is never echoed into the error.
    InvalidSignatureHex,
    /// The key identifier was empty (after trimming whitespace).
    EmptyKeyId,
}

impl fmt::Display for SharePacketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SharePacketError::UnsupportedFormat(found) => {
                write!(f, "unsupported share packet format {found:?}")
            }
            SharePacketError::UnknownKind(found) => {
                write!(f, "unknown share packet kind {found:?}")
            }
            SharePacketError::AccountingMismatch {
                offered,
                shown,
                skipped,
            } => write!(
                f,
                "share packet accounting does not balance: \
                 offered ({offered}) != shown ({shown}) + skipped ({skipped})"
            ),
            SharePacketError::EmptySourceReceiptHash => {
                write!(f, "source receipt hash must not be empty")
            }
            SharePacketError::SecretShaped { class } => {
                write!(f, "payload contains a secret-shaped string ({class})")
            }
            SharePacketError::HashMismatch { stored, recomputed } => write!(
                f,
                "share packet content hash mismatch: stored {stored}, recomputed {recomputed}"
            ),
            SharePacketError::InvalidJson(message) => {
                write!(f, "invalid share packet JSON: {message}")
            }
            SharePacketError::SigningFailed => {
                write!(f, "signing failed: signer returned no signature")
            }
            SharePacketError::InvalidSignatureHex => {
                write!(f, "signer returned an empty or non-hex signature")
            }
            SharePacketError::EmptyKeyId => {
                write!(f, "signature key_id must not be empty")
            }
        }
    }
}

impl std::error::Error for SharePacketError {}

/// One `mn-share/1` packet: a redacted payload, the source receipt hashes
/// it derives from, the trim accounting, and a content hash over all of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SharePacket {
    /// Always [`SHARE_PACKET_FORMAT`] in a minted packet.
    pub format: String,
    /// What kind of receipt this packet certifies.
    pub kind: SharePacketKind,
    /// The already-redacted payload being shared.
    pub payload: Value,
    /// Hashes of the source receipts this packet was collected from.
    pub source_receipt_hashes: Vec<String>,
    /// Audience-trim accounting; must balance (see [`ShareAccounting`]).
    pub accounting: ShareAccounting,
    /// SHA-256 (hex) of the canonical form of every other field.
    pub content_hash: String,
}

impl SharePacket {
    /// Mint a packet: validate the accounting, the source hashes and the
    /// payload, then seal the packet with its content hash.
    pub fn mint(
        kind: SharePacketKind,
        payload: Value,
        source_receipt_hashes: Vec<String>,
        accounting: ShareAccounting,
    ) -> Result<Self, SharePacketError> {
        if !accounting.is_balanced() {
            return Err(SharePacketError::AccountingMismatch {
                offered: accounting.offered,
                shown: accounting.shown,
                skipped: accounting.skipped,
            });
        }
        if source_receipt_hashes
            .iter()
            .any(|hash| hash.trim().is_empty())
        {
            return Err(SharePacketError::EmptySourceReceiptHash);
        }
        if let Some(class) = secret_class_in_value(&payload) {
            return Err(SharePacketError::SecretShaped { class });
        }
        let mut packet = SharePacket {
            format: SHARE_PACKET_FORMAT.to_string(),
            kind,
            payload,
            source_receipt_hashes,
            accounting,
            content_hash: String::new(),
        };
        packet.content_hash = compute_content_hash(&packet);
        Ok(packet)
    }

    /// Check this packet end to end: format, accounting invariant, source
    /// hash entries, secret-shaped payload strings, and the content hash
    /// recomputed from the remaining fields. Any failure is named; a packet
    /// that fails stays readable as *unverified* data (spec §4.5).
    pub fn verify(&self) -> Result<(), SharePacketError> {
        if self.format != SHARE_PACKET_FORMAT {
            return Err(SharePacketError::UnsupportedFormat(self.format.clone()));
        }
        if !self.accounting.is_balanced() {
            return Err(SharePacketError::AccountingMismatch {
                offered: self.accounting.offered,
                shown: self.accounting.shown,
                skipped: self.accounting.skipped,
            });
        }
        if self
            .source_receipt_hashes
            .iter()
            .any(|hash| hash.trim().is_empty())
        {
            return Err(SharePacketError::EmptySourceReceiptHash);
        }
        if let Some(class) = secret_class_in_value(&self.payload) {
            return Err(SharePacketError::SecretShaped { class });
        }
        let recomputed = self.recomputed_content_hash();
        if recomputed != self.content_hash {
            return Err(SharePacketError::HashMismatch {
                stored: self.content_hash.clone(),
                recomputed,
            });
        }
        Ok(())
    }

    /// Whether the stored content hash matches the recomputed hash.
    pub fn hash_matches(&self) -> bool {
        self.recomputed_content_hash() == self.content_hash
    }

    /// The content hash this packet's fields produce right now.
    pub fn recomputed_content_hash(&self) -> String {
        compute_content_hash(self)
    }

    /// The canonical JSON form of the whole packet, hash included.
    pub fn to_canonical_json(&self) -> String {
        canonical_json(&serde_json::to_value(self).unwrap_or_default())
    }

    /// Parse a packet from JSON and verify it. A tampered document is
    /// rejected here, naming the failing check; use plain deserialisation
    /// plus [`SharePacket::verify`] to inspect an unverified packet.
    pub fn parse(input: &str) -> Result<Self, SharePacketError> {
        let packet: SharePacket = serde_json::from_str(input)
            .map_err(|err| SharePacketError::InvalidJson(err.to_string()))?;
        packet.verify()?;
        Ok(packet)
    }
}

impl FromStr for SharePacket {
    type Err = SharePacketError;

    fn from_str(input: &str) -> Result<Self, SharePacketError> {
        SharePacket::parse(input)
    }
}

/// Build (mint) a share packet from its kind, an already-redacted payload,
/// the source receipt hashes it derives from, and the audience-trim
/// accounting. Equivalent to [`SharePacket::mint`].
pub fn build_share_packet(
    kind: SharePacketKind,
    payload: Value,
    source_receipt_hashes: Vec<String>,
    accounting: ShareAccounting,
) -> Result<SharePacket, SharePacketError> {
    SharePacket::mint(kind, payload, source_receipt_hashes, accounting)
}

/// The only signature algorithm named by a [`SignatureEnvelope`] in this
/// slice. The value is part of the wire shape: a caller-supplied signer /
/// verifier closure must implement exactly this algorithm.
pub const SIGNATURE_ALG_ED25519: &str = "ed25519";

/// A detached signature over one packet's [`signature_preimage`].
///
/// The envelope travels *alongside* a packet, never inside it: signing a
/// packet does not change its bytes, its `content_hash`, or its canonical
/// form, and a packet with no envelope is simply an unsigned packet (see
/// [`SigVerdict::Unsigned`]). This type carries no key material — `key_id`
/// names the signer's key so a verifier can look it up in its own trust
/// store, and the secret half of the key stays with the caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignatureEnvelope {
    /// Always [`SIGNATURE_ALG_ED25519`] for envelopes minted here.
    pub alg: String,
    /// Identifier of the signing key, as the verifier's trust store knows it.
    pub key_id: String,
    /// The signature over [`signature_preimage`], hex-encoded (lowercase).
    pub signature_hex: String,
    /// Signing time as Unix epoch milliseconds.
    pub signed_at_ms: i64,
}

/// The outcome of [`verify_signature`].
///
/// `Unsigned` is not a failure: it is the back-compatible verdict for a
/// packet with no envelope, and it carries no endorsement. `UnknownKey`
/// is kept distinct from `Invalid` because "the verifier has never heard
/// of this key" is a statement about the trust store, not proof that the
/// signature is wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SigVerdict {
    /// No envelope was supplied; the packet is unendorsed but may still
    /// pass its own content-hash checks.
    Unsigned,
    /// The envelope is well-formed, the packet itself verifies, and the
    /// verifier recognised `key_id` and accepted the signature.
    Valid,
    /// The envelope is malformed (unknown `alg`, empty/non-hex signature),
    /// or the packet failed its own checks, or the verifier recognised
    /// the key and rejected the signature.
    Invalid,
    /// The verifier does not know `key_id` (or the envelope names no key).
    UnknownKey,
}

impl SigVerdict {
    /// The stable wire name of this verdict.
    pub fn as_str(&self) -> &'static str {
        match self {
            SigVerdict::Unsigned => "unsigned",
            SigVerdict::Valid => "valid",
            SigVerdict::Invalid => "invalid",
            SigVerdict::UnknownKey => "unknown_key",
        }
    }
}

impl fmt::Display for SigVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The exact bytes a signature covers for `packet`: the stored
/// `content_hash` (as text), a `\n` separator, then the canonical JSON of
/// the whole packet including that hash.
///
/// Binding both the stored hash string and the full canonical form means
/// a signature stops matching whether a field is edited in place (the
/// canonical form changes) or the edit is re-sealed with a fresh content
/// hash (both halves change). This construction is part of the signing
/// format: changing it afterwards would invalidate every existing
/// signature, so a caller implementing a real signer/verifier must
/// reproduce it exactly — which is why it is public.
pub fn signature_preimage(packet: &SharePacket) -> Vec<u8> {
    let mut preimage = Vec::with_capacity(packet.content_hash.len() + 1 + 128);
    preimage.extend_from_slice(packet.content_hash.as_bytes());
    preimage.push(b'\n');
    preimage.extend_from_slice(packet.to_canonical_json().as_bytes());
    preimage
}

/// Sign `packet` under `key_id`, returning a detached [`SignatureEnvelope`].
///
/// `signer_fn` is caller-supplied: it receives the [`signature_preimage`]
/// bytes and returns the hex-encoded signature, or `None` when it cannot
/// sign (no key loaded, user refused, …), which becomes
/// [`SharePacketError::SigningFailed`]. This crate never sees key material.
///
/// Only a packet that passes [`SharePacket::verify`] can be signed —
/// signing a tampered packet would bless bytes its own hash rejects. The
/// packet is borrowed and never modified, so its `content_hash` and
/// canonical form are identical before and after signing.
pub fn sign_packet<F>(
    packet: &SharePacket,
    key_id: &str,
    signer_fn: F,
) -> Result<SignatureEnvelope, SharePacketError>
where
    F: Fn(&[u8]) -> Option<String>,
{
    packet.verify()?;
    let key_id = key_id.trim();
    if key_id.is_empty() {
        return Err(SharePacketError::EmptyKeyId);
    }
    let signature_hex =
        signer_fn(&signature_preimage(packet)).ok_or(SharePacketError::SigningFailed)?;
    let signature_hex = signature_hex.trim().to_ascii_lowercase();
    if signature_hex.is_empty() || hex::decode(&signature_hex).is_err() {
        return Err(SharePacketError::InvalidSignatureHex);
    }
    Ok(SignatureEnvelope {
        alg: SIGNATURE_ALG_ED25519.to_string(),
        key_id: key_id.to_string(),
        signature_hex,
        signed_at_ms: unix_now_ms(),
    })
}

/// Verify `envelope` over `packet` using a caller-supplied verifier.
///
/// `envelope` is `Option<&SignatureEnvelope>` so the unsigned case is
/// expressible in the same call: `None` yields [`SigVerdict::Unsigned`]
/// without consulting the verifier at all, keeping packets minted before
/// signing existed verifiable (and honestly labelled unendorsed).
///
/// `verifier_fn` receives the [`signature_preimage`] bytes, the
/// envelope's `key_id`, and its `signature_hex`, and returns:
///
/// - `Some(true)` — the key is recognised and the signature accepts;
/// - `Some(false)` — the key is recognised and the signature rejects
///   ([`SigVerdict::Invalid`]);
/// - `None` — the key is not in the verifier's trust store
///   ([`SigVerdict::UnknownKey`]).
///
/// An envelope naming an algorithm other than [`SIGNATURE_ALG_ED25519`],
/// or carrying an empty/non-hex signature, is [`SigVerdict::Invalid`]
/// without calling the verifier; an empty `key_id` is
/// [`SigVerdict::UnknownKey`]. A packet that fails its own
/// [`SharePacket::verify`] is also `Invalid`: a signature over bytes that
/// no longer match their content hash must never read as `Valid`.
pub fn verify_signature<F>(
    packet: &SharePacket,
    envelope: Option<&SignatureEnvelope>,
    verifier_fn: F,
) -> SigVerdict
where
    F: Fn(&[u8], &str, &str) -> Option<bool>,
{
    let Some(envelope) = envelope else {
        return SigVerdict::Unsigned;
    };
    if envelope.alg != SIGNATURE_ALG_ED25519 {
        return SigVerdict::Invalid;
    }
    let key_id = envelope.key_id.trim();
    if key_id.is_empty() {
        return SigVerdict::UnknownKey;
    }
    let signature_hex = envelope.signature_hex.trim();
    if signature_hex.is_empty() || hex::decode(signature_hex).is_err() {
        return SigVerdict::Invalid;
    }
    if packet.verify().is_err() {
        return SigVerdict::Invalid;
    }
    match verifier_fn(&signature_preimage(packet), key_id, signature_hex) {
        Some(true) => SigVerdict::Valid,
        Some(false) => SigVerdict::Invalid,
        None => SigVerdict::UnknownKey,
    }
}

/// Current Unix epoch time in milliseconds (`0` if the system clock is
/// set before the epoch).
fn unix_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// SHA-256 (hex) of the canonical JSON of `packet` with `content_hash`
/// removed — the hash a minted packet seals itself with.
pub fn compute_content_hash(packet: &SharePacket) -> String {
    let mut preimage = serde_json::to_value(packet).unwrap_or_default();
    if let Value::Object(fields) = &mut preimage {
        fields.remove("content_hash");
    }
    let mut hasher = Sha256::new();
    hasher.update(canonical_json(&preimage).as_bytes());
    hex::encode(hasher.finalize())
}

/// Canonical JSON: object keys sorted, no insignificant whitespace, arrays
/// in order, scalars exactly as `serde_json` renders them. Two values that
/// are logically equal canonicalise to the same string regardless of the
/// key order they were written with, which is what makes the content hash
/// reproducible by any reader.
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => out.push_str(&serde_json::to_string(text).unwrap_or_default()),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(fields) => {
            let mut keys: Vec<&String> = fields.keys().collect();
            keys.sort_unstable();
            out.push('{');
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push(':');
                write_canonical(&fields[*key], out);
            }
            out.push('}');
        }
    }
}

/// The secret-shaped class found in `text`, if any. Deliberately minimal —
/// a case-insensitive denylist of credential-assignment shapes plus the
/// `AKIA…` access-key prefix and private-key block markers, and a
/// `Bearer <token>` shape. Returns the class name only, never the text, so
/// a hit can be logged without leaking the secret (spec §5.2 step 3, §6).
pub fn secret_class_in_text(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("begin private key") || lower.contains("private key-----") {
        return Some("private_key_block");
    }
    if text.contains("AKIA") {
        return Some("access_key_id");
    }
    if lower.contains("token=") {
        return Some("token_assignment");
    }
    if lower.contains("password=") || lower.contains("passwd=") {
        return Some("password_assignment");
    }
    if lower.contains("secret=") {
        return Some("secret_assignment");
    }
    if lower.contains("api_key=") || lower.contains("api-key=") || lower.contains("apikey=") {
        return Some("api_key_assignment");
    }
    if has_bearer_token_shape(&lower) {
        return Some("bearer_token");
    }
    None
}

/// Whether `lower` (already lowercased) contains `bearer ` followed by a
/// token character, so the bare English word alone does not trip the scan.
fn has_bearer_token_shape(lower: &str) -> bool {
    lower.match_indices("bearer ").any(|(at, _)| {
        lower[at + "bearer ".len()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'))
    })
}

/// The secret-shaped class found anywhere in a payload value — string
/// values and object keys, traversed in sorted-key order so the reported
/// class is deterministic. `None` means no denylist shape matched, not
/// that the payload is provably secret-free.
pub fn secret_class_in_value(value: &Value) -> Option<&'static str> {
    match value {
        Value::String(text) => secret_class_in_text(text),
        Value::Array(items) => items.iter().find_map(secret_class_in_value),
        Value::Object(fields) => {
            let mut keys: Vec<&String> = fields.keys().collect();
            keys.sort_unstable();
            keys.into_iter().find_map(|key| {
                secret_class_in_text(key).or_else(|| secret_class_in_value(&fields[key]))
            })
        }
        _ => None,
    }
}

/// Whether a payload value contains any secret-shaped string (see
/// [`secret_class_in_value`]).
pub fn contains_secret_shaped(value: &Value) -> bool {
    secret_class_in_value(value).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_accounting() -> ShareAccounting {
        ShareAccounting {
            offered: 3,
            shown: 2,
            skipped: 1,
        }
    }

    fn sample_packet() -> SharePacket {
        build_share_packet(
            SharePacketKind::Impact,
            json!({
                "claim": "charge has 14 callers",
                "callers": ["billing", "checkout"],
                "meta": {"b": 2, "a": 1},
            }),
            vec!["aa11bb22".to_string(), "cc33dd44".to_string()],
            sample_accounting(),
        )
        .unwrap()
    }

    #[test]
    fn mint_parse_round_trip() {
        let packet = sample_packet();
        assert_eq!(packet.format, "mn-share/1");
        assert_eq!(packet.content_hash.len(), 64);
        assert!(
            packet
                .content_hash
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        packet.verify().unwrap();

        let parsed = SharePacket::parse(&packet.to_canonical_json()).unwrap();
        assert_eq!(parsed, packet);

        // Key order in the source document must not change the hash.
        let reordered = build_share_packet(
            SharePacketKind::Impact,
            serde_json::from_str::<Value>(
                r#"{"meta":{"a":1,"b":2},"callers":["billing","checkout"],"claim":"charge has 14 callers"}"#,
            )
            .unwrap(),
            vec!["aa11bb22".to_string(), "cc33dd44".to_string()],
            sample_accounting(),
        )
        .unwrap();
        assert_eq!(reordered.content_hash, packet.content_hash);
        assert_eq!(reordered.to_canonical_json(), packet.to_canonical_json());
    }

    #[test]
    fn canonical_json_sorts_keys() {
        assert_eq!(
            canonical_json(&json!({"b": 1, "a": [true, null]})),
            r#"{"a":[true,null],"b":1}"#
        );
    }

    #[test]
    fn tamper_detection_names_hash_mismatch() {
        let mut tampered = sample_packet();
        tampered.payload = json!({"claim": "charge has 900 callers"});

        let err = tampered.verify().unwrap_err();
        assert!(
            matches!(err, SharePacketError::HashMismatch { .. }),
            "{err:?}"
        );
        assert!(!tampered.hash_matches());

        // The tampered serialised form is rejected at parse time too.
        let err = SharePacket::parse(&tampered.to_canonical_json()).unwrap_err();
        assert!(
            matches!(err, SharePacketError::HashMismatch { .. }),
            "{err:?}"
        );
    }

    #[test]
    fn accounting_invariant_enforced_at_mint_and_verify() {
        let unbalanced = ShareAccounting {
            offered: 3,
            shown: 1,
            skipped: 1,
        };
        assert!(!unbalanced.is_balanced());
        assert!(matches!(
            ShareAccounting::try_new(3, 1, 1),
            Err(SharePacketError::AccountingMismatch { .. })
        ));
        assert!(matches!(
            build_share_packet(
                SharePacketKind::Session,
                json!({"claim": "x"}),
                vec!["aa11".to_string()],
                unbalanced,
            ),
            Err(SharePacketError::AccountingMismatch { .. })
        ));

        // Even with a freshly recomputed (self-consistent) hash, verify
        // refuses a packet whose counts do not balance.
        let mut packet = sample_packet();
        packet.accounting = unbalanced;
        packet.content_hash = compute_content_hash(&packet);
        assert!(packet.hash_matches());
        assert!(matches!(
            packet.verify(),
            Err(SharePacketError::AccountingMismatch { .. })
        ));
    }

    #[test]
    fn secret_shaped_payload_rejected_without_echoing_text() {
        let err = build_share_packet(
            SharePacketKind::Session,
            json!({"note": "deployed with token=abc123secret"}),
            vec!["aa11".to_string()],
            sample_accounting(),
        )
        .unwrap_err();
        assert_eq!(
            err,
            SharePacketError::SecretShaped {
                class: "token_assignment"
            }
        );
        assert!(!err.to_string().contains("abc123secret"), "{err}");

        assert_eq!(
            secret_class_in_value(&json!({"k": "AKIAIOSFODNN7EXAMPLE"})),
            Some("access_key_id")
        );
        assert_eq!(
            secret_class_in_text("Authorization: Bearer abc.def"),
            Some("bearer_token")
        );
        assert!(contains_secret_shaped(
            &json!([{"deep": ["password=hunter2"]}])
        ));
        assert_eq!(
            secret_class_in_value(&json!({"claim": "14 callers, token count reviewed"})),
            None
        );
    }

    #[test]
    fn unsupported_format_and_empty_source_hash_rejected() {
        let mut packet = sample_packet();
        packet.format = "mn-share/0".to_string();
        packet.content_hash = compute_content_hash(&packet);
        assert!(matches!(
            packet.verify(),
            Err(SharePacketError::UnsupportedFormat(_))
        ));

        assert!(matches!(
            build_share_packet(
                SharePacketKind::Digest,
                json!({"claim": "x"}),
                vec![String::new()],
                sample_accounting(),
            ),
            Err(SharePacketError::EmptySourceReceiptHash)
        ));
    }

    #[test]
    fn kind_wire_names_round_trip() {
        assert_eq!(
            "impact-receipt".parse::<SharePacketKind>().unwrap(),
            SharePacketKind::Impact
        );
        assert_eq!(
            "digest".parse::<SharePacketKind>().unwrap(),
            SharePacketKind::Digest
        );
        assert_eq!(SharePacketKind::Forget.to_string(), "forget");
        assert!("nope".parse::<SharePacketKind>().is_err());
    }

    // Deterministic test double ONLY — not a real signature scheme and not
    // key material anyone should reuse. The "signature" is the hex SHA-256
    // of a fixed public test string plus the preimage, so anyone can forge
    // it; it merely stands in for a caller-supplied signing closure so the
    // sign/verify plumbing can be exercised offline. Its 64-hex-char length
    // is the double's, not an ed25519 signature's.
    const TEST_KEY_ID: &str = "test-key-1";

    fn fake_sign(preimage: &[u8]) -> Option<String> {
        let mut hasher = Sha256::new();
        hasher.update(b"test-double-not-a-real-key:");
        hasher.update(preimage);
        Some(hex::encode(hasher.finalize()))
    }

    fn fake_verify(preimage: &[u8], key_id: &str, signature_hex: &str) -> Option<bool> {
        if key_id != TEST_KEY_ID {
            return None; // this double's trust store knows only TEST_KEY_ID
        }
        let expected = fake_sign(preimage)?;
        Some(expected.eq_ignore_ascii_case(signature_hex.trim()))
    }

    #[test]
    fn sign_then_verify_round_trip_and_envelope_shape() {
        let packet = sample_packet();
        let before = packet.clone();

        let envelope = sign_packet(&packet, TEST_KEY_ID, fake_sign).unwrap();

        // Signing borrows the packet: bytes and content hash are untouched.
        assert_eq!(packet, before);
        packet.verify().unwrap();

        assert_eq!(envelope.alg, SIGNATURE_ALG_ED25519);
        assert_eq!(envelope.alg, "ed25519");
        assert_eq!(envelope.key_id, TEST_KEY_ID);
        assert!(
            envelope.signed_at_ms > 0,
            "signed_at_ms={}",
            envelope.signed_at_ms
        );
        assert_eq!(envelope.signature_hex.len(), 64); // the double's SHA-256 hex
        assert!(hex::decode(&envelope.signature_hex).is_ok());

        // Wire shape is exactly the four named fields.
        let value = serde_json::to_value(&envelope).unwrap();
        let object = value.as_object().unwrap();
        assert_eq!(object.len(), 4);
        assert_eq!(object["alg"], json!("ed25519"));
        assert_eq!(object["key_id"], json!(TEST_KEY_ID));
        assert_eq!(object["signature_hex"], json!(envelope.signature_hex));
        assert!(object["signed_at_ms"].is_number());
        let round_tripped: SignatureEnvelope = serde_json::from_value(value).unwrap();
        assert_eq!(round_tripped, envelope);

        assert_eq!(
            verify_signature(&packet, Some(&envelope), fake_verify),
            SigVerdict::Valid
        );
        assert_eq!(SigVerdict::Valid.to_string(), "valid");
    }

    #[test]
    fn signature_preimage_binds_content_hash_and_canonical_packet() {
        let packet = sample_packet();
        let preimage = signature_preimage(&packet);
        assert!(preimage.starts_with(packet.content_hash.as_bytes()));
        assert!(String::from_utf8_lossy(&preimage).contains(&packet.to_canonical_json()));

        let mut tampered = packet.clone();
        tampered.payload = json!({"claim": "charge has 900 callers"});
        assert_ne!(signature_preimage(&tampered), preimage);
    }

    #[test]
    fn unsigned_packet_verifies_as_unsigned_without_consulting_verifier() {
        let packet = sample_packet();
        assert_eq!(
            verify_signature(&packet, None, fake_verify),
            SigVerdict::Unsigned
        );
        assert_eq!(SigVerdict::Unsigned.as_str(), "unsigned");

        // The back-compatible path must not call the verifier at all.
        assert_eq!(
            verify_signature(&packet, None, |_, _, _| panic!(
                "unsigned path consulted the verifier"
            )),
            SigVerdict::Unsigned
        );
    }

    #[test]
    fn tampered_or_swapped_signature_is_invalid() {
        let packet = sample_packet();
        let envelope = sign_packet(&packet, TEST_KEY_ID, fake_sign).unwrap();

        // Payload edited after signing: its own checks fail, and in any
        // case the signature no longer covers these bytes.
        let mut tampered = packet.clone();
        tampered.payload = json!({"claim": "charge has 900 callers"});
        assert_eq!(
            verify_signature(&tampered, Some(&envelope), fake_verify),
            SigVerdict::Invalid
        );

        // Even re-sealed with a fresh self-consistent content hash, the old
        // signature does not cover the new bytes.
        let mut rehashed = tampered.clone();
        rehashed.content_hash = compute_content_hash(&rehashed);
        assert!(rehashed.hash_matches());
        assert_eq!(
            verify_signature(&rehashed, Some(&envelope), fake_verify),
            SigVerdict::Invalid
        );

        // An envelope minted for a different packet does not transfer.
        let other = build_share_packet(
            SharePacketKind::Impact,
            json!({"claim": "charge has 3 callers"}),
            vec!["aa11bb22".to_string()],
            sample_accounting(),
        )
        .unwrap();
        let other_envelope = sign_packet(&other, TEST_KEY_ID, fake_sign).unwrap();
        assert_eq!(
            verify_signature(&packet, Some(&other_envelope), fake_verify),
            SigVerdict::Invalid
        );
    }

    #[test]
    fn unknown_key_is_distinct_from_invalid_signature() {
        let packet = sample_packet();

        // Signed under a key this verifier's trust store has never heard of.
        let unknown_envelope = sign_packet(&packet, "no-such-key", fake_sign).unwrap();
        assert_eq!(
            verify_signature(&packet, Some(&unknown_envelope), fake_verify),
            SigVerdict::UnknownKey
        );

        // Known key, wrong (but well-formed hex) signature bytes.
        let mut wrong_signature = sign_packet(&packet, TEST_KEY_ID, fake_sign).unwrap();
        wrong_signature.signature_hex = "00".repeat(32);
        assert_eq!(
            verify_signature(&packet, Some(&wrong_signature), fake_verify),
            SigVerdict::Invalid
        );
    }

    #[test]
    fn signer_failures_and_malformed_envelopes_are_named() {
        let packet = sample_packet();

        // Signer refuses / returns garbage / names no key.
        assert!(matches!(
            sign_packet(&packet, TEST_KEY_ID, |_| None),
            Err(SharePacketError::SigningFailed)
        ));
        assert!(matches!(
            sign_packet(&packet, TEST_KEY_ID, |_| Some("not-hex!".to_string())),
            Err(SharePacketError::InvalidSignatureHex)
        ));
        assert!(matches!(
            sign_packet(&packet, "  ", fake_sign),
            Err(SharePacketError::EmptyKeyId)
        ));

        // A tampered packet cannot be signed at all.
        let mut tampered = packet.clone();
        tampered.payload = json!({"claim": "charge has 900 callers"});
        assert!(sign_packet(&tampered, TEST_KEY_ID, fake_sign).is_err());

        // Malformed envelopes verify as Invalid/UnknownKey, never Valid
        // and never a panic, without reaching the verifier's decision.
        let valid = sign_packet(&packet, TEST_KEY_ID, fake_sign).unwrap();

        let mut wrong_alg = valid.clone();
        wrong_alg.alg = "rsa".to_string();
        assert_eq!(
            verify_signature(&packet, Some(&wrong_alg), fake_verify),
            SigVerdict::Invalid
        );

        let mut bad_hex = valid.clone();
        bad_hex.signature_hex = "zz".to_string();
        assert_eq!(
            verify_signature(&packet, Some(&bad_hex), fake_verify),
            SigVerdict::Invalid
        );

        let mut no_key = valid;
        no_key.key_id = String::new();
        assert_eq!(
            verify_signature(&packet, Some(&no_key), fake_verify),
            SigVerdict::UnknownKey
        );
    }
}
