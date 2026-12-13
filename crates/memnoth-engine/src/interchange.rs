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

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Wire format identifier for interchange records.
pub const INTERCHANGE_FORMAT: &str = "mem-interchange/1";

/// How far recorded time may precede valid time before a record is flagged
/// quarantined: one day, in milliseconds. The tolerance absorbs ordinary
/// clock skew between systems without rewriting any timestamp.
pub const RECORDED_SKEW_TOLERANCE_MS: i64 = 86_400_000;

/// What happened to a field during a mapping: it was dropped, it survives
/// only in approximated form, or it is quarantined for review instead of
/// being trusted as-is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LossDisposition {
    /// The field has no counterpart on the other side and was not carried.
    Dropped,
    /// The field was carried in a weaker or verbatim-but-uninterpreted form.
    Approximated,
    /// The field breaks a validity rule; the caller should review before use.
    Quarantined,
}

impl LossDisposition {
    /// The stable lowercase name of this disposition.
    pub fn as_str(&self) -> &'static str {
        match self {
            LossDisposition::Dropped => "dropped",
            LossDisposition::Approximated => "approximated",
            LossDisposition::Quarantined => "quarantined",
        }
    }
}

/// One labelled loss from a mapping: which field, what happened to it, and
/// why. Loss lines are the whole honesty contract of this module — a
/// mapping with something to report returns it here, never in a log line
/// the caller might miss.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LossLine {
    /// The field the loss concerns (for example `embedding` or `kind`).
    pub field: String,
    /// Whether the field was dropped, approximated, or quarantined.
    pub disposition: LossDisposition,
    /// Human-readable reason, safe to show a reviewer.
    pub detail: String,
}

impl LossLine {
    /// Build a loss line for `field`.
    pub fn new(field: &str, disposition: LossDisposition, detail: String) -> Self {
        LossLine {
            field: field.to_string(),
            disposition,
            detail,
        }
    }
}

impl fmt::Display for LossLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({}): {}",
            self.field,
            self.disposition.as_str(),
            self.detail
        )
    }
}

/// The kind of an interchange record. Known kinds serialise to their short
/// wire names; anything else is preserved verbatim as [`Self::Other`] so an
/// unrecognised kind round-trips instead of being silently reclassified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterchangeKind {
    /// An asserted fact.
    Fact,
    /// A recorded decision.
    Decision,
    /// A stated preference.
    Preference,
    /// A repeatable procedure.
    Procedure,
    /// An entity header.
    Entity,
    /// A typed relation between entities.
    Relation,
    /// A reference to a source episode rather than a distilled belief.
    Episode,
    /// A kind this build does not name, preserved verbatim.
    Other(String),
}

impl InterchangeKind {
    /// The wire name of this kind; for [`Self::Other`] the preserved label.
    pub fn as_str(&self) -> &str {
        match self {
            InterchangeKind::Fact => "fact",
            InterchangeKind::Decision => "decision",
            InterchangeKind::Preference => "preference",
            InterchangeKind::Procedure => "procedure",
            InterchangeKind::Entity => "entity",
            InterchangeKind::Relation => "relation",
            InterchangeKind::Episode => "episode",
            InterchangeKind::Other(label) => label,
        }
    }

    /// Parse a kind label. Known names match case-insensitively; any other
    /// non-blank label is preserved verbatim as [`Self::Other`].
    pub fn from_label(label: &str) -> Self {
        match label.trim().to_ascii_lowercase().as_str() {
            "fact" => InterchangeKind::Fact,
            "decision" => InterchangeKind::Decision,
            "preference" => InterchangeKind::Preference,
            "procedure" => InterchangeKind::Procedure,
            "entity" => InterchangeKind::Entity,
            "relation" => InterchangeKind::Relation,
            "episode" => InterchangeKind::Episode,
            _ => InterchangeKind::Other(label.trim().to_string()),
        }
    }

    /// Whether this kind is one this build names explicitly.
    pub fn is_known(&self) -> bool {
        !matches!(self, InterchangeKind::Other(_))
    }
}

impl Serialize for InterchangeKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for InterchangeKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KindVisitor;

        impl serde::de::Visitor<'_> for KindVisitor {
            type Value = InterchangeKind;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an interchange record kind string")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(InterchangeKind::from_label(value))
            }

            fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(InterchangeKind::from_label(&value))
            }
        }

        deserializer.deserialize_str(KindVisitor)
    }
}

/// The provenance fields that travel with a record: who asserted it and
/// from what source. `actor` and `source_ref` are the attribution floor —
/// a record missing either is unattributable and flagged quarantined. The
/// remaining fields carry the fuller local shape when the source system
/// has it; all are optional so a partial source is labelled, not invented.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterchangeProvenance {
    /// Who or what produced the record (an agent, a person, an importer).
    pub actor: String,
    /// Reference to the source the record was taken from (a session, a
    /// file, a message).
    pub source_ref: String,
    /// Content hash of the source, when the source system provides one.
    pub source_hash: Option<String>,
    /// Run the record was produced in, when known.
    pub run_id: Option<String>,
    /// The person the run acts for, when known.
    pub user: Option<String>,
    /// Turn within the run, when known.
    pub turn: Option<u64>,
    /// File the belief references or was recorded against, when known.
    pub file: Option<String>,
    /// Line within the file, when known.
    pub line: Option<usize>,
}

impl InterchangeProvenance {
    /// Whether the record can be attributed: a named actor and a source
    /// reference are both present.
    pub fn is_attributable(&self) -> bool {
        !self.actor.trim().is_empty() && !self.source_ref.trim().is_empty()
    }

    /// Render as the JSON string a local row stores: the known fields that
    /// are present, nothing for the ones that are not.
    pub fn to_local_json(&self) -> String {
        let mut fields = serde_json::Map::new();
        if !self.run_id.as_deref().unwrap_or("").trim().is_empty() {
            fields.insert(
                "run_id".to_string(),
                serde_json::Value::String(self.run_id.clone().unwrap_or_default()),
            );
        }
        if !self.actor.trim().is_empty() {
            fields.insert(
                "agent".to_string(),
                serde_json::Value::String(self.actor.clone()),
            );
        }
        if let Some(user) = &self.user
            && !user.trim().is_empty()
        {
            fields.insert("user".to_string(), serde_json::Value::String(user.clone()));
        }
        if let Some(turn) = self.turn {
            fields.insert("turn".to_string(), serde_json::Value::from(turn));
        }
        if let Some(file) = &self.file
            && !file.trim().is_empty()
        {
            fields.insert("file".to_string(), serde_json::Value::String(file.clone()));
        }
        if let Some(line) = self.line {
            fields.insert("line".to_string(), serde_json::Value::from(line));
        }
        if !self.source_ref.trim().is_empty() {
            fields.insert(
                "source_ref".to_string(),
                serde_json::Value::String(self.source_ref.clone()),
            );
        }
        if let Some(hash) = &self.source_hash
            && !hash.trim().is_empty()
        {
            fields.insert(
                "source_hash".to_string(),
                serde_json::Value::String(hash.clone()),
            );
        }
        serde_json::Value::Object(fields).to_string()
    }
}

/// One belief in interchange form: stable external identity, kind, content,
/// provenance, and the valid/recorded windows. Times are milliseconds
/// since the epoch; `None` means open-ended (or unmodelled, for recorded
/// time a source system never captured).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InterchangeRecord {
    /// Namespaced identifier stable outside this vault — never a local
    /// integer row id.
    pub external_id: String,
    /// What sort of record this is.
    pub kind: InterchangeKind,
    /// The record's text content.
    pub content: String,
    /// The subject the content is about, when the record has one.
    pub subject: Option<String>,
    /// Confidence in the range 0..=1; `None` means unmodelled — a mapper
    /// must never invent a value on import.
    pub confidence: Option<f64>,
    /// Valid-from: when the statement started holding in the world.
    pub valid_from_ms: i64,
    /// Valid-to: when it stopped holding; `None` = still current.
    pub valid_to_ms: Option<i64>,
    /// Recorded-at: when this system came to hold the belief.
    pub recorded_at_ms: Option<i64>,
    /// Invalidated-at: when this system stopped holding it, if ever.
    pub invalidated_at_ms: Option<i64>,
    /// Who asserted the record and from what source.
    pub provenance: InterchangeProvenance,
    /// External ids of records this one supersedes.
    pub supersedes: Vec<String>,
    /// Source-system fields with no typed home here, preserved verbatim
    /// under their source key. Receivers either restore them (local
    /// provenance and metadata keys) or list them as approximated loss.
    pub extensions: BTreeMap<String, String>,
}

impl InterchangeRecord {
    /// Build a record with open-ended windows and no confidence modelling.
    pub fn new(
        external_id: &str,
        kind: InterchangeKind,
        content: &str,
        valid_from_ms: i64,
        provenance: InterchangeProvenance,
    ) -> Self {
        InterchangeRecord {
            external_id: external_id.to_string(),
            kind,
            content: content.to_string(),
            subject: None,
            confidence: None,
            valid_from_ms,
            valid_to_ms: None,
            recorded_at_ms: None,
            invalidated_at_ms: None,
            provenance,
            supersedes: Vec::new(),
            extensions: BTreeMap::new(),
        }
    }

    /// Whether this record was valid at instant `as_of_ms`.
    pub fn valid_at(&self, as_of_ms: i64) -> bool {
        self.valid_from_ms <= as_of_ms && self.valid_to_ms.is_none_or(|to| to > as_of_ms)
    }
}

/// A vault-side record: the local row shape the mapping reads from and
/// writes to. `local_id` is the vault's own integer id (`0` on import
/// means unassigned — the caller that writes the row assigns it).
/// `embedding` and the local supersession links exist only on this side,
/// which is exactly why export must report them as loss.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalRecord {
    /// Vault-local integer id; rowids never leave the vault.
    pub local_id: i64,
    /// Stable external identity, when one has been assigned.
    pub external_id: Option<String>,
    /// Local kind label (free-form on the vault side).
    pub kind: String,
    /// The record's text content.
    pub content: String,
    /// The subject the content is about, when present.
    pub subject: Option<String>,
    /// Confidence in 0..=1 if modelled; `None` = unmodelled.
    pub confidence: Option<f64>,
    /// Valid-from, milliseconds since the epoch.
    pub valid_from_ms: i64,
    /// Valid-to; `None` = still current.
    pub valid_to_ms: Option<i64>,
    /// Recorded-at; `None` = not captured locally.
    pub recorded_at_ms: Option<i64>,
    /// Invalidated-at (revoked/closed), if the row is closed.
    pub invalidated_at_ms: Option<i64>,
    /// Provenance as the JSON string stored on the local row.
    pub provenance_json: String,
    /// Row metadata as a JSON string (`"{}"` when empty).
    pub metadata_json: String,
    /// Embedding vector for the content, when one is stored. Has no
    /// interchange field and is dropped on export, with a loss line.
    pub embedding: Option<Vec<f32>>,
    /// Local ids this record supersedes. Export cannot resolve them to
    /// external ids without a lookup, so they are reported as loss.
    pub supersedes_local_ids: Vec<i64>,
}

/// The result of [`export_record`]: the interchange record plus every loss
/// the export incurred, in the order the fields were mapped.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportedRecord {
    /// The record in interchange form.
    pub record: InterchangeRecord,
    /// Labelled losses; empty means the export was lossless.
    pub loss: Vec<LossLine>,
}

/// The result of [`import_record`]: the local record plus every loss the
/// import incurred, in the order `validate` checks run, then guidance for
/// the mapping steps.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedRecord {
    /// The record in local form.
    pub record: LocalRecord,
    /// Labelled losses; empty means the import was lossless.
    pub loss: Vec<LossLine>,
}

/// Quarantine lines for a record whose windows, confidence, identity, or
/// provenance break the interchange rules: a blank external id, a valid
/// window that ends at or before it starts, recorded time implausibly
/// before valid time, an invalidated time before valid time, a confidence
/// outside 0..=1, or missing attribution. An empty result means the record
/// is well-formed — it says nothing about whether its content is true.
pub fn validate_interchange_record(record: &InterchangeRecord) -> Vec<LossLine> {
    let mut loss = Vec::new();
    if record.external_id.trim().is_empty() {
        loss.push(LossLine::new(
            "external_id",
            LossDisposition::Quarantined,
            "external id is blank".to_string(),
        ));
    }
    loss.extend(interval_loss(
        record.valid_from_ms,
        record.valid_to_ms,
        record.recorded_at_ms,
        record.invalidated_at_ms,
    ));
    if let Some(confidence) = record.confidence
        && !valid_confidence(confidence)
    {
        loss.push(LossLine::new(
            "confidence",
            LossDisposition::Quarantined,
            format!("confidence {confidence} is outside 0..=1; import drops it to unmodelled"),
        ));
    }
    if !record.provenance.is_attributable() {
        loss.push(LossLine::new(
            "provenance",
            LossDisposition::Quarantined,
            "actor and source reference are required for attribution".to_string(),
        ));
    }
    loss
}

/// Map a vault-side record into interchange form. Fields with no
/// interchange counterpart (the embedding, unresolved local supersession
/// links) and fields that only survive weakened (an unmodelled external
/// id, an unnamed kind, out-of-range confidence, missing provenance)
/// are reported in the result's loss list; nothing vanishes silently.
pub fn export_record(local: &LocalRecord) -> ExportedRecord {
    let mut loss = Vec::new();

    let external_id = match &local.external_id {
        Some(id) if !id.trim().is_empty() => id.trim().to_string(),
        _ => {
            loss.push(LossLine::new(
                "external_id",
                LossDisposition::Approximated,
                format!(
                    "no external id assigned; exported as local:{} and the \
                     receiver must treat it as provisional",
                    local.local_id
                ),
            ));
            format!("local:{}", local.local_id)
        }
    };

    let kind = InterchangeKind::from_label(&local.kind);
    if !kind.is_known() {
        loss.push(LossLine::new(
            "kind",
            LossDisposition::Approximated,
            if kind.as_str().is_empty() {
                "blank local kind exported as unnamed other".to_string()
            } else {
                format!(
                    "local kind '{}' has no interchange name; preserved \
                     verbatim as other",
                    kind.as_str()
                )
            },
        ));
    }

    let confidence = match local.confidence {
        None => None,
        Some(value) if valid_confidence(value) => Some(value),
        Some(value) => {
            loss.push(LossLine::new(
                "confidence",
                LossDisposition::Approximated,
                format!("confidence {value} is outside 0..=1; exported as unmodelled"),
            ));
            None
        }
    };

    loss.extend(interval_loss(
        local.valid_from_ms,
        local.valid_to_ms,
        local.recorded_at_ms,
        local.invalidated_at_ms,
    ));

    let mut extensions = BTreeMap::new();
    let provenance = provenance_from_local_json(&local.provenance_json, &mut extensions);
    if !provenance.is_attributable() {
        loss.push(LossLine::new(
            "provenance",
            LossDisposition::Approximated,
            "local provenance is missing, unreadable, or lacks actor/source; \
             exported partial and flagged"
                .to_string(),
        ));
    }
    if let Some(line) = metadata_to_extensions(&local.metadata_json, &mut extensions) {
        loss.push(line);
    }

    if let Some(embedding) = &local.embedding
        && !embedding.is_empty()
    {
        loss.push(LossLine::new(
            "embedding",
            LossDisposition::Dropped,
            format!(
                "embedding vector ({} values) has no interchange field",
                embedding.len()
            ),
        ));
    }
    if !local.supersedes_local_ids.is_empty() {
        loss.push(LossLine::new(
            "supersedes",
            LossDisposition::Dropped,
            format!(
                "{} local supersession link(s) have no external-id mapping \
                 in this export",
                local.supersedes_local_ids.len()
            ),
        ));
    }

    ExportedRecord {
        record: InterchangeRecord {
            external_id,
            kind,
            content: local.content.clone(),
            subject: local
                .subject
                .as_ref()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            confidence,
            valid_from_ms: local.valid_from_ms,
            valid_to_ms: local.valid_to_ms,
            recorded_at_ms: local.recorded_at_ms,
            invalidated_at_ms: local.invalidated_at_ms,
            provenance,
            supersedes: Vec::new(),
            extensions,
        },
        loss,
    }
}

/// Map an interchange record into local form, assigning it `local_id`.
/// Validation failures come back as quarantined loss lines and the values
/// are still mapped verbatim, so the caller decides the record's fate with
/// the full picture in hand. Supersession links to external ids cannot
/// resolve to local rows here and are reported dropped; extensions are
/// restored into provenance/metadata where their key says so and otherwise
/// preserved in metadata, each with its own approximated loss line.
pub fn import_record(record: &InterchangeRecord, local_id: i64) -> ImportedRecord {
    let mut loss = validate_interchange_record(record);

    let kind = record.kind.as_str().to_string();
    if !record.kind.is_known() {
        loss.push(LossLine::new(
            "kind",
            LossDisposition::Approximated,
            if kind.is_empty() {
                "unnamed other kind imported with a blank local kind".to_string()
            } else {
                format!("kind '{kind}' has no local name bound to it; imported verbatim")
            },
        ));
    }

    let confidence = record.confidence.filter(|value| valid_confidence(*value));

    let mut provenance_fields: serde_json::Map<String, serde_json::Value> =
        match serde_json::from_str::<serde_json::Value>(&record.provenance.to_local_json()) {
            Ok(serde_json::Value::Object(fields)) => fields,
            _ => serde_json::Map::new(),
        };
    let mut metadata_fields = serde_json::Map::new();
    let mut extension_keys: Vec<&String> = record.extensions.keys().collect();
    extension_keys.sort_unstable();
    for key in extension_keys {
        let value = extension_value(&record.extensions[key]);
        if let Some(rest) = key.strip_prefix("provenance.") {
            provenance_fields.insert(rest.to_string(), value);
        } else {
            metadata_fields.insert(key.clone(), value);
            loss.push(LossLine::new(
                "extensions",
                LossDisposition::Approximated,
                format!("extension '{key}' preserved in metadata, not interpreted"),
            ));
        }
    }
    if !record.supersedes.is_empty() {
        loss.push(LossLine::new(
            "supersedes",
            LossDisposition::Dropped,
            format!(
                "{} supersession link(s) to external ids cannot resolve to \
                 local rows during import",
                record.supersedes.len()
            ),
        ));
    }

    ImportedRecord {
        record: LocalRecord {
            local_id,
            external_id: Some(record.external_id.trim().to_string()),
            kind,
            content: record.content.clone(),
            subject: record.subject.clone(),
            confidence,
            valid_from_ms: record.valid_from_ms,
            valid_to_ms: record.valid_to_ms,
            recorded_at_ms: record.recorded_at_ms,
            invalidated_at_ms: record.invalidated_at_ms,
            provenance_json: serde_json::Value::Object(provenance_fields).to_string(),
            metadata_json: if metadata_fields.is_empty() {
                "{}".to_string()
            } else {
                serde_json::Value::Object(metadata_fields).to_string()
            },
            embedding: None,
            supersedes_local_ids: Vec::new(),
        },
        loss,
    }
}

/// Why a record is excluded from a publish run: its external id and the
/// first deny marker that matched it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishExclusion {
    /// External id of the excluded record.
    pub external_id: String,
    /// The deny marker (as supplied by the caller) that matched.
    pub matched_marker: String,
}

/// The deny markers (trimmed, in the caller's order, blanks skipped) that
/// appear in `record`. Matching is a case-insensitive substring search
/// over the external id, content, subject, provenance actor/source/file,
/// and extension keys and values, joined with newlines so a marker cannot
/// match across a field boundary. An empty marker list excludes nothing.
pub fn denied_markers_in_record(record: &InterchangeRecord, deny_markers: &[&str]) -> Vec<String> {
    let mut haystack = String::new();
    let mut push_field = |text: &str| {
        haystack.push_str(text);
        haystack.push('\n');
    };
    push_field(&record.external_id);
    push_field(&record.content);
    if let Some(subject) = &record.subject {
        push_field(subject);
    }
    push_field(&record.provenance.actor);
    push_field(&record.provenance.source_ref);
    if let Some(file) = &record.provenance.file {
        push_field(file);
    }
    for (key, value) in &record.extensions {
        push_field(key);
        push_field(value);
    }
    let haystack = haystack.to_lowercase();

    let mut matched: Vec<String> = Vec::new();
    for marker in deny_markers {
        let marker = marker.trim();
        if marker.is_empty() || matched.iter().any(|seen| seen == marker) {
            continue;
        }
        if haystack.contains(&marker.to_lowercase()) {
            matched.push(marker.to_string());
        }
    }
    matched
}

/// Whether any deny marker appears in `record` (see
/// [`denied_markers_in_record`]).
pub fn is_excluded_from_publish(record: &InterchangeRecord, deny_markers: &[&str]) -> bool {
    !denied_markers_in_record(record, deny_markers).is_empty()
}

/// The publish exclusion for `record`, if one applies: the record's
/// external id and the first matching deny marker — the pair a publish
/// ledger entry needs. `None` means the record carries no deny marker.
pub fn publish_exclusion(
    record: &InterchangeRecord,
    deny_markers: &[&str],
) -> Option<PublishExclusion> {
    denied_markers_in_record(record, deny_markers)
        .into_iter()
        .next()
        .map(|matched_marker| PublishExclusion {
            external_id: record.external_id.clone(),
            matched_marker,
        })
}

/// One named capability a peer advertises. The name is opaque and stored
/// verbatim: matching is exact and case-sensitive, with no trimming or
/// other normalisation, so two peers agree on a capability only when they
/// spell it identically.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Cap(
    /// The capability name, exactly as advertised.
    pub String,
);

impl Cap {
    /// Build a capability from an advertised name, stored verbatim.
    pub fn new(name: &str) -> Self {
        Cap(name.to_string())
    }

    /// The advertised name, exactly as stored.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Cap {
    fn from(name: &str) -> Self {
        Cap::new(name)
    }
}

impl From<String> for Cap {
    fn from(name: String) -> Self {
        Cap(name)
    }
}

impl From<&String> for Cap {
    fn from(name: &String) -> Self {
        Cap(name.clone())
    }
}

impl fmt::Display for Cap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The outcome of [`negotiate`]: the local capabilities the remote side
/// also advertises, and the local capabilities it does not. Capabilities
/// the remote side advertises that the local side did not offer appear in
/// neither list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NegotiationResult {
    /// Local capabilities the remote side also advertises, in local order
    /// with duplicates removed.
    pub agreed: Vec<Cap>,
    /// Local capabilities the remote side does not advertise, in local
    /// order with duplicates removed.
    pub refused: Vec<Cap>,
}

/// Negotiate capabilities between a local and a remote peer by pure
/// intersection. A local capability is agreed when the remote list
/// advertises the same name (exact, case-sensitive match — see [`Cap`]);
/// otherwise it is refused. Both lists preserve local order and keep only
/// the first occurrence of a duplicated local capability, so the result
/// is deterministic for duplicated inputs on either side. Remote-only
/// capabilities are not reported: they were never offered locally.
///
/// An empty local list agrees and refuses nothing; an empty remote list
/// refuses every (deduplicated) local capability.
pub fn negotiate(local_caps: &[Cap], remote_caps: &[Cap]) -> NegotiationResult {
    let remote: HashSet<&str> = remote_caps.iter().map(|cap| cap.as_str()).collect();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut result = NegotiationResult::default();
    for cap in local_caps {
        if !seen.insert(cap.as_str()) {
            continue;
        }
        if remote.contains(cap.as_str()) {
            result.agreed.push(cap.clone());
        } else {
            result.refused.push(cap.clone());
        }
    }
    result
}

/// Render a [`NegotiationResult`] as two human-readable lines: `agreed:` and
/// `refused:`, each holding that side's capability labels in the order the
/// result stores them, separated by `, `. An empty side renders as `none`.
/// Pure: no vault access, no network, no clock — only the result is read.
pub fn render_negotiation_text(result: &NegotiationResult) -> String {
    let render = |caps: &[Cap]| {
        if caps.is_empty() {
            "none".to_string()
        } else {
            caps.iter()
                .map(|cap| cap.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    format!(
        "agreed: {}\nrefused: {}",
        render(&result.agreed),
        render(&result.refused)
    )
}

fn valid_confidence(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}

fn interval_loss(
    valid_from_ms: i64,
    valid_to_ms: Option<i64>,
    recorded_at_ms: Option<i64>,
    invalidated_at_ms: Option<i64>,
) -> Vec<LossLine> {
    let mut loss = Vec::new();
    if let Some(valid_to) = valid_to_ms
        && valid_to <= valid_from_ms
    {
        loss.push(LossLine::new(
            "valid_to",
            LossDisposition::Quarantined,
            "valid_to is not after valid_from".to_string(),
        ));
    }
    if let Some(recorded_at) = recorded_at_ms {
        let earliest = valid_from_ms
            .checked_sub(RECORDED_SKEW_TOLERANCE_MS)
            .unwrap_or(i64::MIN);
        if recorded_at < earliest {
            loss.push(LossLine::new(
                "recorded_at",
                LossDisposition::Quarantined,
                "recorded_at precedes valid_from by more than the tolerated skew".to_string(),
            ));
        }
    }
    if let Some(invalidated_at) = invalidated_at_ms
        && invalidated_at < valid_from_ms
    {
        loss.push(LossLine::new(
            "invalidated_at",
            LossDisposition::Quarantined,
            "invalidated_at is before valid_from".to_string(),
        ));
    }
    loss
}

/// Read the known provenance keys out of a local JSON string. Unknown keys
/// are preserved into `extensions` under a `provenance.` prefix so they
/// ride along instead of vanishing. Anything unreadable — blank, not a
/// JSON object — yields a default (unattributable) provenance.
fn provenance_from_local_json(
    json: &str,
    extensions: &mut BTreeMap<String, String>,
) -> InterchangeProvenance {
    let mut provenance = InterchangeProvenance::default();
    let Ok(serde_json::Value::Object(fields)) =
        serde_json::from_str::<serde_json::Value>(json.trim())
    else {
        return provenance;
    };
    let text = |key: &str| fields.get(key).and_then(|v| v.as_str()).map(str::to_string);
    provenance.actor = text("agent").unwrap_or_default();
    provenance.source_ref = text("source_ref").unwrap_or_default();
    provenance.source_hash = text("source_hash").filter(|s| !s.trim().is_empty());
    provenance.run_id = text("run_id").filter(|s| !s.trim().is_empty());
    provenance.user = text("user").filter(|s| !s.trim().is_empty());
    provenance.turn = fields.get("turn").and_then(|v| v.as_u64());
    provenance.file = text("file").filter(|s| !s.trim().is_empty());
    provenance.line = fields
        .get("line")
        .and_then(|v| v.as_u64())
        .and_then(|n| usize::try_from(n).ok());
    for (key, value) in &fields {
        if !matches!(
            key.as_str(),
            "agent" | "source_ref" | "source_hash" | "run_id" | "user" | "turn" | "file" | "line"
        ) {
            let stored = match value {
                serde_json::Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            extensions.insert(format!("provenance.{key}"), stored);
        }
    }
    provenance
}

/// Fold a local metadata JSON string into `extensions`. Object keys keep
/// their names unless they collide (then they gain a `metadata.` prefix);
/// a non-object or unreadable value is preserved verbatim under `metadata`
/// and, when unreadable, reported as an approximated loss.
fn metadata_to_extensions(
    json: &str,
    extensions: &mut BTreeMap<String, String>,
) -> Option<LossLine> {
    let trimmed = json.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return None;
    }
    match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(serde_json::Value::Object(fields)) => {
            for (key, value) in fields {
                let stored_key = if extensions.contains_key(&key) || key.starts_with("provenance.")
                {
                    format!("metadata.{key}")
                } else {
                    key
                };
                let stored = match value {
                    serde_json::Value::String(text) => text,
                    other => other.to_string(),
                };
                extensions.insert(stored_key, stored);
            }
            None
        }
        Ok(_) => {
            extensions.insert("metadata".to_string(), trimmed.to_string());
            None
        }
        Err(_) => {
            extensions.insert("metadata".to_string(), trimmed.to_string());
            Some(LossLine::new(
                "metadata",
                LossDisposition::Approximated,
                "metadata is not valid JSON; preserved verbatim in extensions".to_string(),
            ))
        }
    }
}

/// An extension value back into JSON form: parse it when it was stored as
/// JSON text, otherwise keep it as the plain string it is.
fn extension_value(stored: &str) -> serde_json::Value {
    serde_json::from_str::<serde_json::Value>(stored)
        .unwrap_or_else(|_| serde_json::Value::String(stored.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_FROM: i64 = 1_700_000_000_000;

    fn sample_local() -> LocalRecord {
        LocalRecord {
            local_id: 7,
            external_id: Some("urn:example:fact:1".to_string()),
            kind: "fact".to_string(),
            content: "Retries use exponential backoff, max 3".to_string(),
            subject: Some("error handling".to_string()),
            confidence: Some(0.9),
            valid_from_ms: VALID_FROM,
            valid_to_ms: None,
            recorded_at_ms: Some(VALID_FROM + 3_600_000),
            invalidated_at_ms: None,
            provenance_json: r#"{"run_id":"run-1","agent":"child-a","user":"priya","turn":3,"file":"src/lib.rs","line":42,"source_ref":"session-9"}"#
                .to_string(),
            metadata_json: "{}".to_string(),
            embedding: Some(vec![0.1, 0.2, 0.3]),
            supersedes_local_ids: Vec::new(),
        }
    }

    fn sample_record() -> InterchangeRecord {
        let mut record = InterchangeRecord::new(
            "urn:example:fact:1",
            InterchangeKind::Fact,
            "Retries use exponential backoff, max 3",
            VALID_FROM,
            InterchangeProvenance {
                actor: "child-a".to_string(),
                source_ref: "session-9".to_string(),
                ..InterchangeProvenance::default()
            },
        );
        record.subject = Some("error handling".to_string());
        record.confidence = Some(0.9);
        record.recorded_at_ms = Some(VALID_FROM + 3_600_000);
        record
    }

    fn loss_fields(loss: &[LossLine]) -> Vec<&str> {
        loss.iter().map(|line| line.field.as_str()).collect()
    }

    #[test]
    fn export_import_round_trip_preserves_core_fields() {
        let exported = export_record(&sample_local());
        // Only the embedding has no interchange field.
        assert_eq!(loss_fields(&exported.loss), ["embedding"]);
        assert_eq!(exported.loss[0].disposition, LossDisposition::Dropped);
        assert_eq!(exported.record.external_id, "urn:example:fact:1");
        assert_eq!(exported.record.kind, InterchangeKind::Fact);
        assert!(exported.record.provenance.is_attributable());
        assert_eq!(exported.record.provenance.turn, Some(3));
        assert_eq!(exported.record.provenance.line, Some(42));

        let imported = import_record(&exported.record, 7);
        assert!(imported.loss.is_empty(), "{:?}", imported.loss);
        assert_eq!(imported.record.local_id, 7);
        assert_eq!(imported.record.kind, "fact");
        assert_eq!(
            imported.record.content,
            "Retries use exponential backoff, max 3"
        );
        assert_eq!(imported.record.subject.as_deref(), Some("error handling"));
        assert_eq!(imported.record.confidence, Some(0.9));
        assert_eq!(imported.record.valid_from_ms, VALID_FROM);
        assert_eq!(imported.record.recorded_at_ms, Some(VALID_FROM + 3_600_000));
        assert!(imported.record.embedding.is_none());
        let provenance: serde_json::Value =
            serde_json::from_str(&imported.record.provenance_json).unwrap();
        assert_eq!(provenance["agent"], "child-a");
        assert_eq!(provenance["source_ref"], "session-9");
        assert_eq!(provenance["line"], 42);
    }

    #[test]
    fn export_labels_every_unrepresentable_field() {
        let mut local = sample_local();
        local.external_id = None;
        local.kind = "gotcha".to_string();
        local.confidence = Some(1.5);
        local.provenance_json = "{}".to_string();
        local.embedding = None;
        local.supersedes_local_ids = vec![3, 4];

        let exported = export_record(&local);
        assert_eq!(exported.record.external_id, "local:7");
        assert_eq!(
            exported.record.kind,
            InterchangeKind::Other("gotcha".to_string())
        );
        assert_eq!(exported.record.confidence, None);
        let fields = loss_fields(&exported.loss);
        for expected in [
            "external_id",
            "kind",
            "confidence",
            "provenance",
            "supersedes",
        ] {
            assert!(fields.contains(&expected), "{expected} in {fields:?}");
        }
        let supersedes = exported
            .loss
            .iter()
            .find(|line| line.field == "supersedes")
            .unwrap();
        assert_eq!(supersedes.disposition, LossDisposition::Dropped);
        assert!(supersedes.detail.contains("2 local supersession link(s)"));
    }

    #[test]
    fn unknown_provenance_and_metadata_keys_ride_in_extensions() {
        let mut local = sample_local();
        local.embedding = None;
        local.provenance_json =
            r#"{"agent":"child-a","source_ref":"session-9","ticket":"ENG-1"}"#.to_string();
        local.metadata_json = r#"{"team":"core","provenance.ticket":"from-metadata"}"#.to_string();

        let exported = export_record(&local);
        assert!(
            exported.loss.is_empty(),
            "preserved keys are not loss: {:?}",
            exported.loss
        );
        assert_eq!(
            exported.record.extensions.get("provenance.ticket").unwrap(),
            "ENG-1"
        );
        assert_eq!(exported.record.extensions.get("team").unwrap(), "core");
        assert_eq!(
            exported
                .record
                .extensions
                .get("metadata.provenance.ticket")
                .unwrap(),
            "from-metadata"
        );

        let imported = import_record(&exported.record, 7);
        let provenance: serde_json::Value =
            serde_json::from_str(&imported.record.provenance_json).unwrap();
        assert_eq!(provenance["ticket"], "ENG-1");
        let metadata: serde_json::Value =
            serde_json::from_str(&imported.record.metadata_json).unwrap();
        assert_eq!(metadata["team"], "core");
        assert_eq!(metadata["metadata.provenance.ticket"], "from-metadata");
    }

    #[test]
    fn import_quarantines_bad_windows_identity_and_provenance() {
        let mut record = sample_record();
        record.external_id = "  ".to_string();
        record.valid_to_ms = Some(VALID_FROM - 1);
        record.recorded_at_ms = Some(VALID_FROM - RECORDED_SKEW_TOLERANCE_MS - 1);
        record.invalidated_at_ms = Some(VALID_FROM - 5);
        record.provenance.actor = String::new();
        record.confidence = Some(2.0);

        let lines = validate_interchange_record(&record);
        let fields = loss_fields(&lines);
        for expected in [
            "external_id",
            "valid_to",
            "recorded_at",
            "invalidated_at",
            "confidence",
            "provenance",
        ] {
            assert!(fields.contains(&expected), "{expected} in {fields:?}");
        }
        assert!(
            lines
                .iter()
                .all(|line| line.disposition == LossDisposition::Quarantined)
        );

        // Import still maps the values, drops the bad confidence to
        // unmodelled, and carries the quarantine lines to the caller.
        let imported = import_record(&record, 1);
        assert_eq!(imported.record.confidence, None);
        assert!(imported.loss.iter().any(|line| {
            line.field == "valid_to" && line.disposition == LossDisposition::Quarantined
        }));
    }

    #[test]
    fn import_reports_unresolved_links_extensions_and_unknown_kind() {
        let mut record = sample_record();
        record.kind = InterchangeKind::Other("custom-kind".to_string());
        record.supersedes = vec!["urn:example:fact:0".to_string()];
        record
            .extensions
            .insert("x-transport".to_string(), "retry-queue".to_string());
        record.provenance.source_ref = String::new();

        let imported = import_record(&record, 9);
        assert_eq!(imported.record.kind, "custom-kind");
        assert!(imported.record.supersedes_local_ids.is_empty());
        let metadata: serde_json::Value =
            serde_json::from_str(&imported.record.metadata_json).unwrap();
        assert_eq!(metadata["x-transport"], "retry-queue");

        let extensions = imported
            .loss
            .iter()
            .find(|line| line.field == "extensions")
            .unwrap();
        assert_eq!(extensions.disposition, LossDisposition::Approximated);
        assert!(extensions.detail.contains("x-transport"));
        let supersedes = imported
            .loss
            .iter()
            .find(|line| line.field == "supersedes")
            .unwrap();
        assert_eq!(supersedes.disposition, LossDisposition::Dropped);
        let provenance = imported
            .loss
            .iter()
            .find(|line| line.field == "provenance")
            .unwrap();
        assert_eq!(provenance.disposition, LossDisposition::Quarantined);
    }

    #[test]
    fn well_formed_record_validates_clean() {
        assert!(validate_interchange_record(&sample_record()).is_empty());
        assert!(sample_record().valid_at(VALID_FROM));
        assert!(!sample_record().valid_at(VALID_FROM - 1));
    }

    #[test]
    fn unmodelled_confidence_is_never_invented() {
        let mut local = sample_local();
        local.embedding = None;
        local.confidence = None;
        let exported = export_record(&local);
        assert_eq!(exported.record.confidence, None);
        assert!(!loss_fields(&exported.loss).contains(&"confidence"));
        let imported = import_record(&exported.record, 7);
        assert_eq!(imported.record.confidence, None);
    }

    #[test]
    fn publish_denylist_matches_case_insensitive_substrings() {
        let mut record = sample_record();
        record.content = "Internal-Only: rollout plan".to_string();
        let denied = denied_markers_in_record(&record, &["internal-only", "client:acme", " "]);
        assert_eq!(denied, ["internal-only"]);
        assert!(is_excluded_from_publish(&record, &["internal-only"]));
        assert_eq!(
            publish_exclusion(&record, &["internal-only"]).unwrap(),
            PublishExclusion {
                external_id: "urn:example:fact:1".to_string(),
                matched_marker: "internal-only".to_string(),
            }
        );

        // No markers configured excludes nothing, and a marker split
        // across the content/subject boundary does not match.
        assert!(!is_excluded_from_publish(&record, &[]));
        record.content = "rollout plan".to_string();
        assert_eq!(
            denied_markers_in_record(&record, &["planerror handling"]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn publish_denylist_searches_subject_provenance_and_extensions() {
        let mut record = sample_record();
        record.subject = Some("client:acme migration".to_string());
        assert!(is_excluded_from_publish(&record, &["CLIENT:ACME"]));

        record.subject = None;
        record.provenance.file = Some("notes/client-acme/plan.md".to_string());
        assert!(is_excluded_from_publish(&record, &["client-acme"]));

        record.provenance.file = None;
        record
            .extensions
            .insert("audience".to_string(), "internal-only".to_string());
        assert!(is_excluded_from_publish(&record, &["internal-only"]));
        assert!(!is_excluded_from_publish(&record, &["public-ok"]));
    }

    #[test]
    fn record_json_round_trip_preserves_unknown_kind_verbatim() {
        let mut record = sample_record();
        record.kind = InterchangeKind::Other("custom-kind".to_string());
        let json = serde_json::to_string(&record).unwrap();
        assert!(json.contains(r#""kind":"custom-kind""#), "{json}");
        let parsed: InterchangeRecord = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, record);
        assert_eq!(parsed.kind.as_str(), "custom-kind");
        assert!(!parsed.kind.is_known());
        assert_eq!(
            InterchangeKind::from_label("FACT"),
            InterchangeKind::Fact,
            "known names match case-insensitively"
        );
    }

    fn caps(names: &[&str]) -> Vec<Cap> {
        names.iter().map(|name| Cap::new(name)).collect()
    }

    #[test]
    fn negotiate_full_overlap_agrees_in_local_order() {
        let result = negotiate(
            &caps(&["kv", "sync", "search"]),
            &caps(&["search", "kv", "sync"]),
        );
        assert_eq!(result.agreed, caps(&["kv", "sync", "search"]));
        assert_eq!(result.refused, Vec::<Cap>::new());
    }

    #[test]
    fn negotiate_partial_overlap_splits_in_local_order() {
        let result = negotiate(
            &caps(&["kv", "sync", "search", "presence"]),
            &caps(&["presence", "sync", "telemetry"]),
        );
        assert_eq!(result.agreed, caps(&["sync", "presence"]));
        // `telemetry` is advertised only remotely: never offered locally,
        // so it lands in neither result list.
        assert_eq!(result.refused, caps(&["kv", "search"]));
    }

    #[test]
    fn negotiate_disjoint_refuses_everything_local() {
        let result = negotiate(&caps(&["kv", "sync"]), &caps(&["search"]));
        assert_eq!(result.agreed, Vec::<Cap>::new());
        assert_eq!(result.refused, caps(&["kv", "sync"]));
    }

    #[test]
    fn negotiate_dedupes_both_sides_keeping_first_occurrence() {
        let result = negotiate(
            &caps(&["kv", "sync", "kv", "search", "sync"]),
            &caps(&["sync", "kv", "sync"]),
        );
        assert_eq!(result.agreed, caps(&["kv", "sync"]));
        assert_eq!(result.refused, caps(&["search"]));
    }

    #[test]
    fn negotiate_empty_sides_and_exact_name_matching() {
        let nothing_local = negotiate(&[], &caps(&["kv"]));
        assert_eq!(nothing_local, NegotiationResult::default());

        let nothing_remote = negotiate(&caps(&["kv", "kv"]), &[]);
        assert_eq!(nothing_remote.refused, caps(&["kv"]));

        // Names match exactly: the case differs, so the remote side does
        // not advertise this capability.
        let cased = negotiate(&caps(&["Kv"]), &caps(&["kv"]));
        assert_eq!(cased.agreed, Vec::<Cap>::new());
        assert_eq!(cased.refused, caps(&["Kv"]));
    }

    #[test]
    fn render_negotiation_text_full_overlap() {
        let result = negotiate(
            &caps(&["kv", "sync", "search"]),
            &caps(&["search", "kv", "sync"]),
        );
        assert_eq!(
            render_negotiation_text(&result),
            "agreed: kv, sync, search\nrefused: none"
        );
    }

    #[test]
    fn render_negotiation_text_partial_overlap() {
        let result = negotiate(
            &caps(&["kv", "sync", "search", "presence"]),
            &caps(&["presence", "sync", "telemetry"]),
        );
        assert_eq!(
            render_negotiation_text(&result),
            "agreed: sync, presence\nrefused: kv, search"
        );
    }

    #[test]
    fn render_negotiation_text_disjoint() {
        let result = negotiate(&caps(&["kv", "sync"]), &caps(&["search"]));
        assert_eq!(
            render_negotiation_text(&result),
            "agreed: none\nrefused: kv, sync"
        );
    }

    #[test]
    fn render_negotiation_text_empty_result_shows_none_on_both_lines() {
        assert_eq!(
            render_negotiation_text(&NegotiationResult::default()),
            "agreed: none\nrefused: none"
        );
    }
}
