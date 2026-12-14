//! Wave-6 MC-27 — Notifications resumability: bounded cursor replay plus
//! `list_changed` subscription reporting.
//!
//! A client that disconnects keeps a cursor: the sequence number of the
//! last event it saw. On reconnect it hands that cursor back and this
//! module replays what it missed. Replay is exclusive — only events
//! with `seq > after_seq` are returned — ordered by `seq`, deduplicated
//! by `seq` (the first event supplied for a sequence wins), and bounded
//! by a cap. When more eligible events remain beyond the cap the
//! receipt is `stale: true`: the page was truncated, not the log, and
//! the caller resumes from `next_cursor`.
//!
//! `list_changed` is reported, never claimed. [`run`] echoes the
//! caller-supplied subscription and listening state in the receipt; it
//! opens no listener and claims no notification was delivered. Replay
//! is served from the supplied events whether or not the caller is
//! currently listening, because resumability on reconnect is exactly
//! the path that must work when a live subscription was interrupted.
//!
//! Empty is honest: no eligible events yields an empty page,
//! `stale: false`, and `next_cursor` unchanged at `after_seq`.
//!
//! Pure: no files, no network, no clock.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-resumability/1";

/// Page size assumed by [`run`] when the caller supplies no `cap`.
pub const DEFAULT_CAP: usize = 100;

/// Notification name echoed in [`run`] receipts so a caller can tell
/// which subscription state the receipt is reporting on.
pub const LIST_CHANGED_NOTIFICATION: &str = "notifications/list_changed";

/// One replayable event: a sequence number and the kind of change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// Monotonic sequence number. The cursor is exclusive: a client at
    /// `after_seq` has already seen this event and must not get it again.
    pub seq: u64,
    /// What changed at this sequence number.
    pub kind: String,
}

impl Event {
    /// Build an event from a sequence number and a kind.
    pub fn new(seq: u64, kind: impl Into<String>) -> Self {
        Self {
            seq,
            kind: kind.into(),
        }
    }

    /// Read an [`Event`] from a JSON object with `seq` and `kind` fields.
    /// Missing or wrongly typed fields are an error, not a default: an
    /// event without a sequence cannot be placed against a cursor.
    pub fn from_value(value: &Value) -> Result<Self> {
        let seq = value
            .get("seq")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("event.seq must be a non-negative integer"))?;
        let kind = value
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("event.kind must be a string"))?
            .to_string();
        Ok(Self { seq, kind })
    }
}

/// Replay the events after `after_seq`, in sequence order, up to `cap`.
///
/// Only events with `seq > after_seq` are eligible. Eligible events are
/// sorted by `seq` and deduplicated by `seq`, keeping the first event
/// supplied for each sequence. The receipt carries the page, its
/// `count`, the `next_cursor` to resume from (the last returned `seq`,
/// or `after_seq` when the page is empty), and `remaining`, the number
/// of eligible events still owed after this page.
///
/// `stale` is true exactly when the cap truncated the page — that is,
/// when eligible events remain beyond `cap`. It is an instruction to
/// resume from `next_cursor`, not a claim that events were lost. A
/// `cap` of `0` therefore returns an empty page with `stale: true`
/// whenever any event is eligible.
pub fn replay(events: &[Event], after_seq: u64, cap: usize) -> Value {
    let mut eligible: Vec<&Event> = events
        .iter()
        .filter(|event| event.seq > after_seq)
        .collect();
    eligible.sort_by_key(|event| event.seq);

    let mut deduped: Vec<&Event> = Vec::with_capacity(eligible.len());
    let mut last_seq: Option<u64> = None;
    for event in eligible {
        if last_seq != Some(event.seq) {
            deduped.push(event);
            last_seq = Some(event.seq);
        }
    }

    let total = deduped.len();
    let stale = total > cap;
    let returned = total.min(cap);
    let next_cursor = if returned == 0 {
        after_seq
    } else {
        deduped[returned - 1].seq
    };
    let page: Vec<Value> = deduped
        .iter()
        .take(cap)
        .map(|event| json!({ "seq": event.seq, "kind": event.kind }))
        .collect();

    json!({
        "schema": SCHEMA,
        "events": page,
        "count": returned,
        "after_seq": after_seq,
        "next_cursor": next_cursor,
        "cap": cap,
        "stale": stale,
        "has_more": stale,
        "remaining": total - returned,
    })
}

/// Read an optional non-negative integer field, defaulting when absent.
fn u64_field(args: &Value, name: &str, default: u64) -> Result<u64> {
    match args.get(name) {
        None => Ok(default),
        Some(value) => value
            .as_u64()
            .ok_or_else(|| anyhow!("'{name}' must be a non-negative integer")),
    }
}

/// Read the optional `cap`, defaulting to [`DEFAULT_CAP`] when absent.
fn cap_field(args: &Value) -> Result<usize> {
    let cap = u64_field(args, "cap", DEFAULT_CAP as u64)?;
    usize::try_from(cap).map_err(|_| anyhow!("'cap' does not fit in memory"))
}

/// Read an optional boolean under any of `names`; absent means `false`.
/// A present but non-boolean value is an error rather than silently
/// read as not subscribed or not listening.
fn bool_field(args: &Value, names: &[&str]) -> Result<bool> {
    for name in names {
        if let Some(value) = args.get(name) {
            return value
                .as_bool()
                .ok_or_else(|| anyhow!("'{name}' must be a boolean"));
        }
    }
    Ok(false)
}

/// Read the optional `events` array; absent means an empty log.
fn events_field(args: &Value) -> Result<Vec<Event>> {
    match args.get("events") {
        None => Ok(Vec::new()),
        Some(value) => {
            let items = value
                .as_array()
                .ok_or_else(|| anyhow!("'events' must be an array"))?;
            items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    Event::from_value(item).map_err(|err| anyhow!("events[{index}]: {err}"))
                })
                .collect()
        }
    }
}

/// CLI-shaped entry point: replay the supplied events after the
/// caller's cursor and report the caller's `list_changed`
/// subscription and listening state alongside the page.
///
/// Accepted fields are `events` (an array of `{"seq", "kind"}` objects,
/// absent meaning an empty log), `after_seq` (absent meaning `0`),
/// `cap` (absent meaning [`DEFAULT_CAP`]), `list_changed_subscribed`
/// or `subscribed`, and `listening` or `listen`. Wrongly typed fields
/// are an error. The subscription and listening flags are echoed from
/// the caller's own claim; this module opens no listener and does not
/// claim a notification was sent or delivered.
pub fn run(args: &Value) -> Result<Value> {
    let events = events_field(args)?;
    let after_seq = u64_field(args, "after_seq", 0)?;
    let cap = cap_field(args)?;
    let subscribed = bool_field(args, &["list_changed_subscribed", "subscribed"])?;
    let listening = bool_field(args, &["listening", "listen"])?;

    let mut receipt = replay(&events, after_seq, cap);
    if let Some(object) = receipt.as_object_mut() {
        object.insert(
            "list_changed_notification".to_string(),
            json!(LIST_CHANGED_NOTIFICATION),
        );
        object.insert("list_changed_subscribed".to_string(), json!(subscribed));
        object.insert("listening".to_string(), json!(listening));
    }
    Ok(receipt)
}
