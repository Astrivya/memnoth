//! Vendor-neutral interchange record core (`mem-interchange/1`).
//!
//! Pure data and pure mapping only: no vault access, no network, no clock.
//! A record carries a stable external identity, a kind, its content, the
//! provenance fields that attribute it, and the two times that must survive
//! a move between systems — valid time (when the statement held) and
//! recorded time (when this system came to hold it). Both times are
//! milliseconds since the epoch, matching the temporal store's convention;
//! `None` ends are open-ended.
//!
//! Two mapping directions are provided. [`export_record`] turns a
//! vault-side [`LocalRecord`] into an [`InterchangeRecord`]; [`import_record`]
//! turns one back. Neither direction ever drops or approximates a field
//! silently: anything the other side cannot represent comes back in the
//! result's loss list, one [`LossLine`] per fact, marked dropped,
//! approximated, or quarantined. Returning the lines (rather than an error)
//! leaves the accept/quarantine/reject decision to the caller, which is
//! where a human review step belongs.
//!
//! The publish side is a single exclusion check: [`denied_markers_in_record`]
//! reports which caller-supplied deny markers appear in a record, so a
//! publish step can keep marked records out of public trees by
//! construction. The markers are the caller's policy (a confidential tag, a
//! client name, an internal-only stamp); this module only defines the
//! matching rule — trimmed, case-insensitive substring over the record's
//! identity, content, subject, provenance, and extensions.
//!
//! Capability negotiation is a pure intersection: [`negotiate`] takes the
//! local and remote [`Cap`] lists and returns the local capabilities the
//! remote side also advertises (agreed) and those it does not (refused),
//! each in local order with duplicates removed.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, HashSet};
use std::fmt;
#[cfg(test)]
mod tests;

include!("interchange/core.rs");
include!("interchange/model.rs");
include!("interchange/ops.rs");
include!("interchange/view.rs");
