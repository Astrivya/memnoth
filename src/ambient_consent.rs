//! Wave-6 F01 ambient consent capture: a content-free receipt for a human-started,
//! time-boxed, scoped capture session.
//!
//! This is the capture side of consent. A subject grants a scope at a clock
//! reading; a later revocation is permanent. [`may_retain`] is the gate a
//! caller consults before keeping any derived material, and it is fail-closed:
//! a blank subject, a missing grant or a revoked grant all answer "no".
//!
//! # No resurrection
//!
//! A revoked subject stays revoked at every clock reading. [`capture`] refuses
//! to record a fresh grant for a subject that already has a revoked receipt,
//! so re-consent after withdrawal cannot bring retention back. [`revoke`] keeps
//! the first revocation timestamp, so a repeated revoke cannot move it.
//!
//! # Content-free by construction
//!
//! No raw text, image, audio or episode body is ever a field of a receipt or
//! of [`Consent`]. [`run`] builds every receipt from a fixed set of keys, so a
//! raw payload dropped into the input by a caller is ignored and cannot leak
//! into the output. Persistence, sensors, clocks and command wiring belong to
//! the caller; this module reads no files and touches no network.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag for the receipt this module writes.
pub const SCHEMA: &str = "mn-ambient-consent/1";

/// Raw material is never retained by a capture receipt. Fixed at false; no
/// input can turn it on.
pub const RAW_RETAINED: bool = false;

/// One ambient consent: a scope a subject granted at a point in time, and its
/// revocation. Content-free — raw episode bodies are never stored here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consent {
    /// The human principal who started the session. An empty subject never
    /// matches and is never recorded as a grant.
    pub subject: String,
    /// What the consent covers. Reported verbatim in receipts; the retention
    /// gate matches on subject only, so a wider scope cannot ride in on
    /// another scope's name.
    pub scope: String,
    /// When the consent was captured, in milliseconds since the Unix epoch.
    pub captured_at_ms: u64,
    /// When the consent was revoked. `Some(_)` — at any timestamp — means
    /// revoked, permanently.
    pub revoked_at_ms: Option<u64>,
}

impl Consent {
    /// A freshly granted, unrevoked consent.
    pub fn new(subject: impl Into<String>, scope: impl Into<String>, captured_at_ms: u64) -> Self {
        Self {
            subject: subject.into(),
            scope: scope.into(),
            captured_at_ms,
            revoked_at_ms: None,
        }
    }

    /// Whether this consent has been revoked. Any recorded revocation counts,
    /// even one timestamped in the future: fail-closed beats clock trust.
    pub const fn is_revoked(&self) -> bool {
        self.revoked_at_ms.is_some()
    }
}

/// Whether a subject has any revoked consent. A single veto is permanent and
/// outranks every grant recorded for that subject.
fn is_revoked_subject(consents: &[Consent], subject: &str) -> bool {
    consents
        .iter()
        .any(|consent| consent.subject == subject && consent.is_revoked())
}

/// Record a freshly granted consent at `now`.
///
/// A blank subject or scope is refused, and a subject already revoked is not
/// re-consented: both are no-ops. Unknown subjects are simply added. Revoked
/// receipts are never removed — they are the evidence that a subject must not
/// come back.
pub fn capture(consents: &mut Vec<Consent>, subject: &str, scope: &str, now: u64) {
    if subject.trim().is_empty() || scope.trim().is_empty() {
        return;
    }
    if is_revoked_subject(consents, subject) {
        return;
    }
    consents.push(Consent::new(subject, scope, now));
}

/// Revoke every consent for `subject` at `now`; idempotent.
///
/// A blank subject matches nothing. Unrevoked receipts get
/// `revoked_at_ms = Some(now)`; receipts already revoked keep their first
/// timestamp. Nothing is removed.
pub fn revoke(consents: &mut [Consent], subject: &str, now: u64) {
    if subject.trim().is_empty() {
        return;
    }
    for consent in consents.iter_mut() {
        if consent.subject == subject && !consent.is_revoked() {
            consent.revoked_at_ms = Some(now);
        }
    }
}

/// Whether derived material for `subject` may be retained.
///
/// Pure and fail-closed. `true` only when `subject` is non-blank, at least one
/// consent names it and no consent for it is revoked. A revoked consent is a
/// permanent veto, so a grant added after a revoke cannot restore retention.
pub fn may_retain(consents: &[Consent], subject: &str) -> bool {
    if subject.trim().is_empty() {
        return false;
    }
    let mut granted = false;
    for consent in consents {
        if consent.subject != subject {
            continue;
        }
        if consent.is_revoked() {
            return false;
        }
        granted = true;
    }
    granted
}

/// The operations a receipt call can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Record a new consent for a subject and scope.
    Capture,
    /// Decide whether a subject's derived material may be retained.
    Check,
    /// Revoke every consent for a subject.
    Revoke,
    /// Render every stored consent without changing any.
    List,
}

impl Action {
    /// Every action, in wire order.
    pub const ALL: [Action; 4] = [Action::Capture, Action::Check, Action::Revoke, Action::List];

    /// The stable wire label used in receipts.
    pub const fn as_str(self) -> &'static str {
        match self {
            Action::Capture => "capture",
            Action::Check => "check",
            Action::Revoke => "revoke",
            Action::List => "list",
        }
    }

    /// Parse a wire label. An unknown label is not guessed at.
    pub fn parse(label: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|action| action.as_str() == label)
    }
}

/// What one call asks for, as a JSON object:
///
/// - `action`: one of `capture`, `check`, `revoke`, `list` (default `check`).
/// - `subject`: the principal; `scope` for `capture`.
/// - `now_ms` (or `now`): Unix time in ms, default 0.
/// - `consents`: array of `{subject, scope, captured_at_ms, revoked_at_ms}`.
///
/// Any other field — including raw material — is ignored.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("an ambient-consent call needs a JSON object");
    }

    let action_label = match input.get("action") {
        None => "check",
        Some(Value::String(label)) => label.as_str(),
        Some(_) => bail!("`action` must be a string"),
    };
    let action = Action::parse(action_label)
        .ok_or_else(|| anyhow!("unknown ambient-consent action `{action_label}`"))?;

    let subject = optional_str(input, "subject")?.unwrap_or("");
    let scope = optional_str(input, "scope")?.unwrap_or("");
    let now = now_ms(input)?;
    let mut consents = parse_consents(input)?;

    match action {
        Action::Capture => {
            let before = consents.len();
            capture(&mut consents, subject, scope, now);
            let recorded = consents.len() > before;
            Ok(json!({
                "schema": SCHEMA,
                "action": action.as_str(),
                "subject": subject,
                "scope": scope,
                "captured_at_ms": now,
                "recorded": recorded,
                "may_retain": may_retain(&consents, subject),
                "raw_retained": RAW_RETAINED,
            }))
        }
        Action::Check => Ok(json!({
            "schema": SCHEMA,
            "action": action.as_str(),
            "subject": subject,
            "may_retain": may_retain(&consents, subject),
            "raw_retained": RAW_RETAINED,
        })),
        Action::Revoke => {
            revoke(&mut consents, subject, now);
            Ok(json!({
                "schema": SCHEMA,
                "action": action.as_str(),
                "subject": subject,
                "now_ms": now,
                "may_retain": may_retain(&consents, subject),
                "raw_retained": RAW_RETAINED,
            }))
        }
        Action::List => Ok(json!({
            "schema": SCHEMA,
            "action": action.as_str(),
            "now_ms": now,
            "count": consents.len(),
            "consents": render_consents(&consents),
            "raw_retained": RAW_RETAINED,
        })),
    }
}

/// An optional string field; null and absent both mean "not supplied".
fn optional_str<'a>(obj: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => bail!("`{key}` must be a string"),
    }
}

/// An optional unsigned-integer field, defaulting to 0 when absent.
fn u64_field(obj: &Value, key: &str) -> Result<u64> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(0),
        Some(value) => value
            .as_u64()
            .ok_or_else(|| anyhow!("`{key}` must be an unsigned integer")),
    }
}

/// The clock field, accepting `now_ms` and its `now` alias.
fn now_ms(obj: &Value) -> Result<u64> {
    if obj.get("now_ms").is_some() {
        return u64_field(obj, "now_ms");
    }
    u64_field(obj, "now")
}

/// Read the caller's consents. A malformed entry fails the call; an absent
/// array means no consents.
fn parse_consents(input: &Value) -> Result<Vec<Consent>> {
    let entries = match input.get("consents") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(entries)) => entries,
        Some(_) => bail!("`consents` must be an array"),
    };
    entries
        .iter()
        .map(|entry| {
            let subject = optional_str(entry, "subject")?.unwrap_or("");
            let scope = optional_str(entry, "scope")?.unwrap_or("");
            let captured_at_ms = u64_field(entry, "captured_at_ms")?;
            let revoked_at_ms = match entry.get("revoked_at_ms") {
                None | Some(Value::Null) => None,
                Some(value) => Some(value.as_u64().ok_or_else(|| {
                    anyhow!("`revoked_at_ms` must be an unsigned integer or null")
                })?),
            };
            Ok(Consent {
                subject: subject.to_string(),
                scope: scope.to_string(),
                captured_at_ms,
                revoked_at_ms,
            })
        })
        .collect()
}

/// Every consent as JSON, in order. Metadata only — never raw content.
fn render_consents(consents: &[Consent]) -> Vec<Value> {
    consents
        .iter()
        .map(|consent| {
            json!({
                "subject": consent.subject,
                "scope": consent.scope,
                "captured_at_ms": consent.captured_at_ms,
                "revoked": consent.is_revoked(),
                "revoked_at_ms": consent.revoked_at_ms,
            })
        })
        .collect()
}
