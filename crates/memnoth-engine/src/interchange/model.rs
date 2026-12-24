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
/// Why a record is excluded from a publish run: its external id and the
/// first deny marker that matched it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishExclusion {
    /// External id of the excluded record.
    pub external_id: String,
    /// The deny marker (as supplied by the caller) that matched.
    pub matched_marker: String,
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
