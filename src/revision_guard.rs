//! Wave-6 MC-43 — Revision-token concurrent-write core.
//!
//! A document's revision token is the checksum of its content when a reader
//! opened it. [`write`] is the write gate in its smallest form: it applies
//! the new content only when the token the writer presents still equals the
//! document's current checksum. When the document moved on since the reader
//! opened it, the write is refused with `REVISION_CONFLICT` naming both the
//! expected and the actual checksum, so the caller reloads and retries
//! instead of silently overwriting the intervening edit. A read-only
//! document refuses every write with `READ_ONLY` before the revision is
//! even compared: there is no write to hide behind a matching token.
//!
//! [`run`] is the JSON-shaped receipt over the same core. Refusals are
//! receipts, not errors: a conflict is an expected outcome a caller acts
//! on, while a malformed request (a missing or mistyped field) is an error.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-revision-guard/1";

/// The checked state of one document: its current revision token and
/// whether it may be written at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocState {
    /// Checksum of the document's current content — its revision token.
    pub checksum: String,
    /// Whether the document refuses writes outright.
    pub read_only: bool,
}

impl DocState {
    /// A document viewed from `content`: the token is the checksum of that
    /// content, so a later [`write`] presenting this token applies only
    /// while the document still holds exactly this content.
    pub fn new(content: &str, read_only: bool) -> Self {
        Self {
            checksum: fnv1a_checksum(content),
            read_only,
        }
    }
}

/// Revision checksum of `content`: FNV-1a (64-bit) over its UTF-8 bytes,
/// formatted as 16 lowercase hex digits.
///
/// FNV-1a starts from the 64-bit offset basis `0xcbf29ce484222325` and, for
/// each byte, XORs the byte into the hash then multiplies by the FNV prime
/// `0x100000001b3` (wrapping). It is implemented here with `std` only: no
/// dependency, no table, one pass. It is a change detector, not an
/// integrity proof — it answers "did the content change since this token
/// was taken?", which is all a revision token must answer, and it makes no
/// claim about who changed it.
pub fn fnv1a_checksum(content: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in content.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The applied receipt: the write landed, and `new_checksum` is the token
/// the next writer must present.
fn applied_receipt(
    state: &DocState,
    expected_checksum: &str,
    new_content: &str,
    new_checksum: &str,
) -> Value {
    json!({
        "schema": SCHEMA,
        "status": "applied",
        "outcome": "applied",
        "ok": true,
        "applied": true,
        "refused": false,
        "code": null,
        "reason": null,
        "expected_checksum": expected_checksum,
        "expected": expected_checksum,
        "actual_checksum": state.checksum,
        "actual": state.checksum,
        "previous_checksum": state.checksum,
        "new_checksum": new_checksum,
        "checksum": new_checksum,
        "read_only": state.read_only,
        "content": new_content,
        "new_content": new_content,
    })
}

/// A refused receipt. `code` is `REVISION_CONFLICT` or `READ_ONLY`;
/// `reason` names the expected and actual checksums either way, and the
/// document's own checksum is reported unchanged — nothing was written.
fn refused_receipt(state: &DocState, expected_checksum: &str, code: &str, reason: String) -> Value {
    json!({
        "schema": SCHEMA,
        "status": "refused",
        "outcome": "refused",
        "ok": false,
        "applied": false,
        "refused": true,
        "code": code,
        "error": code,
        "reason": reason,
        "expected_checksum": expected_checksum,
        "expected": expected_checksum,
        "actual_checksum": state.checksum,
        "actual": state.checksum,
        "current_checksum": state.checksum,
        "checksum": state.checksum,
        "new_checksum": null,
        "read_only": state.read_only,
        "content": null,
        "new_content": null,
    })
}

/// Attempt to replace `state`'s content with `new_content`, gated on the
/// revision token the writer captured when it opened the document.
///
/// Order matters. A read-only document refuses first (`READ_ONLY`): no
/// token, matching or otherwise, buys a write there. Otherwise a token
/// that no longer equals the document's current checksum refuses with
/// `REVISION_CONFLICT` naming expected vs actual, so the intervening edit
/// survives and the writer can reload. Only a matching token on a writable
/// document applies, and the receipt carries the new checksum.
pub fn write(state: &DocState, expected_checksum: &str, new_content: &str) -> Value {
    if state.read_only {
        return refused_receipt(
            state,
            expected_checksum,
            "READ_ONLY",
            format!(
                "READ_ONLY: document is read-only \
                 (expected checksum {expected_checksum}, actual checksum {})",
                state.checksum
            ),
        );
    }
    if expected_checksum != state.checksum {
        return refused_receipt(
            state,
            expected_checksum,
            "REVISION_CONFLICT",
            format!(
                "REVISION_CONFLICT: expected checksum {expected_checksum} \
                 != actual checksum {}",
                state.checksum
            ),
        );
    }
    let new_checksum = fnv1a_checksum(new_content);
    applied_receipt(state, expected_checksum, new_content, &new_checksum)
}

/// Read a string field from `args`, accepting any of `aliases`. The first
/// alias present wins; a present-but-mistyped field is an error naming the
/// canonical field, and a wholly absent field is an error too.
fn string_field<'a>(args: &'a Value, aliases: &[&str], canonical: &str) -> Result<&'a str> {
    for alias in aliases {
        if let Some(value) = args.get(*alias) {
            return value
                .as_str()
                .ok_or_else(|| anyhow!("'{canonical}' must be a string"));
        }
    }
    Err(anyhow!("missing '{canonical}' string"))
}

/// JSON-shaped entry point over [`write`].
///
/// `args` carries the document's actual checksum (`checksum`,
/// `current_checksum`, or `actual_checksum`), the writer's expected token
/// (`expected_checksum`, `expected_revision`, `expected`, or
/// `base_checksum`), the replacement text (`new_content`, `content`,
/// `new_text`, or `text`), and optionally `read_only` (default `false`).
/// The receipt is exactly the [`write`] verdict: `applied` with the new
/// checksum, or `refused` with a `READ_ONLY` / `REVISION_CONFLICT` code.
pub fn run(args: &Value) -> Result<Value> {
    let actual = string_field(
        args,
        &["checksum", "current_checksum", "actual_checksum", "actual"],
        "checksum",
    )?;
    let expected = string_field(
        args,
        &[
            "expected_checksum",
            "expected_revision",
            "expected",
            "base_checksum",
        ],
        "expected_checksum",
    )?;
    let new_content = string_field(
        args,
        &["new_content", "content", "new_text", "text"],
        "new_content",
    )?;
    let read_only = match args.get("read_only").or_else(|| args.get("readonly")) {
        Some(value) => value
            .as_bool()
            .ok_or_else(|| anyhow!("'read_only' must be a boolean"))?,
        None => false,
    };
    let state = DocState {
        checksum: actual.to_string(),
        read_only,
    };
    Ok(write(&state, expected, new_content))
}
