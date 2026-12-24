//! Audit destinations: where a memory decision goes so someone else can check it.
//!
//! # The gap this closes
//!
//! The vault already *journals* every supersede, revoke and merge inside the
//! database — but a journal that lives only inside the file it describes cannot
//! answer "was this record edited?" or "did anything leave the machine?". The
//! leaderboard's Post axis asked for exactly that: audit emission existed, audit
//! **destinations** did not.
//!
//! This module adds destinations, and two properties that make the trail worth
//! having:
//!
//! 1. **Tamper evidence.** Events are hash-chained: each event carries the hash
//!    of the previous one, over a length-prefixed canonical encoding. Editing,
//!    reordering or deleting a line breaks the chain, and [`verify_log`] reports
//!    the first sequence number that fails.
//! 2. **Chain continuity across restarts.** [`AuditLedger::resume`] reads an
//!    existing log and continues from its last hash, so a restarted process does
//!    not silently start a second, unrelated chain.
//!
//! # Destinations
//!
//! [`JsonlFileSink`] is the durable one (one JSON object per line, flushed per
//! event so a crash cannot lose an acknowledged decision). [`CallbackSink`] lets
//! an outer layer forward to a webhook, a syslog or an OTel exporter without
//! pulling an HTTP client into the engine. [`TeeSink`] fans out to several.
//!
//! # Redaction
//!
//! An audit line is written to disk and shipped elsewhere, so a value that was
//! never meant to leave the vault must not be able to ride out inside it.
//! [`redact`] masks the value half of secret-looking `KEY=VALUE` pairs and any
//! bearer-token-shaped run before the event is sealed.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
#[cfg(test)]
mod tests;

include!("audit/core.rs");
include!("audit/model.rs");
include!("audit/ops.rs");
