//! Offline-first unified sync manifest for the local CLI sync subsystem.
//!
//! This layer gives every syncable local artifact (vault beliefs, graph snapshot
//! metadata, plans/goals, sessions and checkpoints) one deterministic profile:
//!
//! * a canonical manifest keyed by artifact id, with one revision/hash scheme
//!   for every kind;
//! * tombstones for locally deleted artifacts that suppress older remote copies
//!   during restore, apply and replay;
//! * conflict records when local and remote copies both changed from the same
//!   base revision, keeping both versions on disk until an explicit resolution;
//! * tolerant local scanning: one malformed session/goal/checkpoint file is
//!   reported and skipped without aborting healthy artifacts.
//!
//! Everything here is local-only: no network, no cloud calls and no secrets in
//! logs. `Store` persists plain JSON (canonical bytes) under one sync directory;
//! encrypted transport layers can carry the same manifest/tombstone ids.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const MANIFEST_SCHEMA: &str = "mn-sync-profile/1";
pub const CONFLICTS_SCHEMA: &str = "mn-sync-conflicts-local/1";
pub const STATE_SCHEMA: &str = "mn-sync-offline-state/1";

const ARTIFACTS_FILE: &str = "artifacts.json";
const TOMBSTONES_FILE: &str = "tombstones.json";
const STATE_FILE: &str = "state.json";
const CONFLICTS_FILE: &str = "conflicts.json";
const PROFILE_FILE: &str = "profile.json";

/// One syncable artifact family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Vault,
    Graph,
    Plan,
    Goal,
    Session,
    Checkpoint,
}

impl ArtifactKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vault => "vault",
            Self::Graph => "graph",
            Self::Plan => "plan",
            Self::Goal => "goal",
            Self::Session => "session",
            Self::Checkpoint => "checkpoint",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id.split(':').next()? {
            "vault" => Some(Self::Vault),
            "graph" => Some(Self::Graph),
            "plan" => Some(Self::Plan),
            "goal" => Some(Self::Goal),
            "session" => Some(Self::Session),
            "checkpoint" => Some(Self::Checkpoint),
            _ => None,
        }
    }
}

/// Deterministic JSON serialization: object keys are sorted recursively, arrays
/// keep their order, numbers use serde_json's shortest round-trip form.
pub fn canonical_json(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(true) => "true".to_string(),
        Value::Bool(false) => "false".to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string()),
        Value::Array(items) => {
            let mut out = String::from("[");
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&canonical_json(item));
            }
            out.push(']');
            out
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = String::from("{");
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(
                    &serde_json::to_string(key.as_str()).unwrap_or_else(|_| "\"\"".to_string()),
                );
                out.push(':');
                out.push_str(&canonical_json(&map[*key]));
            }
            out.push('}');
            out
        }
    }
}

/// Canonical bytes for any serializable value.
pub fn canonical_bytes<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let value = serde_json::to_value(value).context("serialising canonical value")?;
    Ok(canonical_json(&value).into_bytes())
}

/// Deterministic content revision for one artifact. It covers identity, kind
/// and canonical payload; bookkeeping fields (version, timestamp, base) never
/// change the content revision.
pub fn artifact_revision(kind: ArtifactKind, id: &str, payload: &Value) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"memnoth-sync-artifact-v1\0");
    hasher.update(kind.as_str().as_bytes());
    hasher.update(b"\0");
    hasher.update(id.as_bytes());
    hasher.update(b"\0");
    hasher.update(canonical_json(payload).as_bytes());
    hasher.finalize().to_hex().to_string()
}

/// One version of a local syncable artifact.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Artifact {
    pub id: String,
    pub kind: ArtifactKind,
    pub revision: String,
    /// Revision this copy was edited from, if any. Carried in manifests so a
    /// receiver can tell a fast-forward from a divergent edit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    pub version: u64,
    pub updated_at: u64,
    pub payload: Value,
}

impl Artifact {
    pub fn new(
        id: impl Into<String>,
        kind: ArtifactKind,
        payload: Value,
        base: Option<String>,
        version: u64,
        updated_at: u64,
    ) -> Self {
        let id = id.into();
        let revision = artifact_revision(kind, &id, &payload);
        Self {
            id,
            kind,
            revision,
            base,
            version,
            updated_at,
            payload,
        }
    }

    /// Recompute the stored revision after loading; returns false when the
    /// persisted revision does not match its payload.
    pub fn revision_matches(&self) -> bool {
        artifact_revision(self.kind, &self.id, &self.payload) == self.revision
    }
}

/// A local deletion marker. It dominates any copy with `version <= version`,
/// so restore/apply/replay cannot resurrect a forgotten artifact.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Tombstone {
    pub id: String,
    pub kind: ArtifactKind,
    pub version: u64,
    pub deleted_at: u64,
    pub device: String,
}

impl Tombstone {
    fn dominates(&self, artifact: &Artifact) -> bool {
        self.id == artifact.id && self.version >= artifact.version
    }
}

fn tombstone_newer(left: &Tombstone, right: &Tombstone) -> bool {
    left.version > right.version
        || (left.version == right.version
            && (left.deleted_at, left.device.as_str()) > (right.deleted_at, right.device.as_str()))
}

/// A malformed or unreadable local file that was skipped during a scan.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct SkippedFile {
    pub kind: String,
    pub path: String,
    pub reason: String,
}

/// Artifact coverage carried in every manifest/profile.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Coverage {
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub vault: u64,
    #[serde(default)]
    pub graph: u64,
    #[serde(default)]
    pub plan: u64,
    #[serde(default)]
    pub goal: u64,
    #[serde(default)]
    pub session: u64,
    #[serde(default)]
    pub checkpoint: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<SkippedFile>,
}

impl Coverage {
    fn from_artifacts<'a>(
        artifacts: impl Iterator<Item = &'a Artifact>,
        skipped: &[SkippedFile],
    ) -> Self {
        let mut coverage = Self {
            skipped: skipped.to_vec(),
            ..Self::default()
        };
        coverage.skipped.sort();
        for artifact in artifacts {
            coverage.total += 1;
            match artifact.kind {
                ArtifactKind::Vault => coverage.vault += 1,
                ArtifactKind::Graph => coverage.graph += 1,
                ArtifactKind::Plan => coverage.plan += 1,
                ArtifactKind::Goal => coverage.goal += 1,
                ArtifactKind::Session => coverage.session += 1,
                ArtifactKind::Checkpoint => coverage.checkpoint += 1,
            }
        }
        coverage
    }
}

/// Unified manifest/profile: entries by id, tombstones by id, deterministic
/// canonical bytes and hash.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProfileManifest {
    pub schema: String,
    pub generation: u64,
    pub device: String,
    pub created_at: u64,
    pub entries: BTreeMap<String, Artifact>,
    #[serde(default)]
    pub tombstones: BTreeMap<String, Tombstone>,
    #[serde(default)]
    pub coverage: Coverage,
}

impl ProfileManifest {
    pub fn new(
        generation: u64,
        device: impl Into<String>,
        created_at: u64,
        entries: BTreeMap<String, Artifact>,
        tombstones: BTreeMap<String, Tombstone>,
        skipped: &[SkippedFile],
    ) -> Self {
        let coverage = Coverage::from_artifacts(entries.values(), skipped);
        Self {
            schema: MANIFEST_SCHEMA.to_string(),
            generation,
            device: device.into(),
            created_at,
            entries,
            tombstones,
            coverage,
        }
    }

    pub fn canonical_bytes(&self) -> Result<Vec<u8>> {
        canonical_bytes(self)
    }

    pub fn hash(&self) -> Result<String> {
        Ok(blake3::hash(&self.canonical_bytes()?).to_hex().to_string())
    }

    /// Validate structure and every artifact hash; used before installing a
    /// snapshot/restore so one corrupted entry cannot silently land.
    pub fn verify(&self) -> Result<()> {
        if self.schema != MANIFEST_SCHEMA {
            bail!("unsupported sync manifest schema `{}`", self.schema);
        }
        for (id, artifact) in &self.entries {
            if id != &artifact.id {
                bail!(
                    "manifest entry key `{id}` does not match artifact id `{}`",
                    artifact.id
                );
            }
            if !artifact.revision_matches() {
                bail!("manifest artifact `{id}` has a revision that does not match its payload");
            }
        }
        for (id, tombstone) in &self.tombstones {
            if id != &tombstone.id {
                bail!(
                    "manifest tombstone key `{id}` does not match its id `{}`",
                    tombstone.id
                );
            }
        }
        Ok(())
    }

    pub fn tombstone_ids(&self) -> Vec<String> {
        self.tombstones.keys().cloned().collect()
    }

    pub fn coverage(&self) -> &Coverage {
        &self.coverage
    }
}

/// A conflict between local and remote copies whose edit histories diverged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictStatus {
    Pending,
    Resolved,
}

/// Explicit resolution choice. Never inferred from timestamps or arrival order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResolutionStrategy {
    Local,
    Remote,
    KeepBoth,
}

impl ResolutionStrategy {
    pub fn parse(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "local" => Ok(Self::Local),
            "remote" => Ok(Self::Remote),
            "keep-both" | "keep_both" | "keepboth" => Ok(Self::KeepBoth),
            other => bail!("unknown conflict resolution `{other}`: use local, remote or keep-both"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
            Self::KeepBoth => "keep-both",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolutionRecord {
    pub strategy: ResolutionStrategy,
    pub resolved_at: u64,
    pub resulting_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_both_id: Option<String>,
}

/// Local conflict record preserving both versions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConflictRecord {
    pub id: String,
    pub kind: ArtifactKind,
    pub base_revision: Option<String>,
    pub local: Artifact,
    pub remote: Artifact,
    pub detected_at: u64,
    pub status: ConflictStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<ResolutionRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
struct ConflictsFile {
    schema: String,
    conflicts: Vec<ConflictRecord>,
}

impl Default for ConflictsFile {
    fn default() -> Self {
        Self {
            schema: CONFLICTS_SCHEMA.to_string(),
            conflicts: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
struct OfflineState {
    schema: String,
    device: String,
    generation: u64,
    known_remote_generation: u64,
    last_sync_at: Option<u64>,
    last_manifest_hash: Option<String>,
    /// Artifact ids last seen successfully by the local scanner, per kind.
    scan_ids: BTreeMap<String, Vec<String>>,
    /// Malformed files skipped during the last local scan.
    skipped: Vec<SkippedFile>,
    /// Local/remote conflicts that were already resolved (diagnostics only).
    resolved_conflicts: u64,
}

impl Default for OfflineState {
    fn default() -> Self {
        Self {
            schema: STATE_SCHEMA.to_string(),
            device: String::new(),
            generation: 0,
            known_remote_generation: 0,
            last_sync_at: None,
            last_manifest_hash: None,
            scan_ids: BTreeMap::new(),
            skipped: Vec::new(),
            resolved_conflicts: 0,
        }
    }
}

/// Persistent counters shown by deep `mn sync status`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OfflineSummary {
    pub artifacts: u64,
    pub tombstones: u64,
    pub conflicts_pending: u64,
    pub conflicts_resolved: u64,
    pub last_sync_at: Option<u64>,
    pub generation: u64,
    pub last_manifest_hash: Option<String>,
    pub skipped: Vec<SkippedFile>,
    pub coverage: Option<Coverage>,
}

/// Outcome of applying a remote manifest/snapshot to local state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApplyOutcome {
    pub changed: bool,
    pub generation: u64,
    pub manifest_hash: String,
    pub applied: u64,
    pub tombstoned: u64,
    pub conflicts_added: u64,
    pub conflicts_pending: u64,
    pub suppressed_by_tombstone: u64,
}

/// Outcome of one explicit conflict resolution.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolutionOutcome {
    pub id: String,
    pub strategy: ResolutionStrategy,
    pub resulting_revision: String,
    pub keep_both_id: Option<String>,
    pub conflicts_pending: u64,
}

/// The offline store: local artifacts, tombstones, base/scan state and
/// conflict records under one directory.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
    device: String,
    artifacts: BTreeMap<String, Artifact>,
    tombstones: BTreeMap<String, Tombstone>,
    state: OfflineState,
    conflicts: Vec<ConflictRecord>,
    load_warnings: Vec<SkippedFile>,
}

impl Store {
    /// Open (or initialize) the offline store under `dir`.
    pub fn open(dir: impl Into<PathBuf>, device: impl Into<String>) -> Result<Self> {
        let dir = dir.into();
        let mut load_warnings = Vec::new();
        let artifacts: BTreeMap<String, Artifact> = load_json_or_default(
            &dir.join(ARTIFACTS_FILE),
            "v2/artifacts.json",
            &mut load_warnings,
        )?;
        let tombstones: BTreeMap<String, Tombstone> = load_json_or_default(
            &dir.join(TOMBSTONES_FILE),
            "v2/tombstones.json",
            &mut load_warnings,
        )?;
        let mut state: OfflineState =
            load_json_or_default(&dir.join(STATE_FILE), "v2/state.json", &mut load_warnings)?;
        if state.schema.is_empty() {
            state.schema = STATE_SCHEMA.to_string();
        }
        let conflicts_file: ConflictsFile = load_json_or_default(
            &dir.join(CONFLICTS_FILE),
            "v2/conflicts.json",
            &mut load_warnings,
        )?;
        let device = {
            let explicit = device.into();
            if explicit.trim().is_empty() {
                if state.device.is_empty() {
                    "local".to_string()
                } else {
                    state.device.clone()
                }
            } else {
                explicit
            }
        };
        state.device = device.clone();
        Ok(Self {
            dir,
            device,
            artifacts,
            tombstones,
            state,
            conflicts: conflicts_file.conflicts,
            load_warnings,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn device(&self) -> &str {
        &self.device
    }

    pub fn artifacts(&self) -> &BTreeMap<String, Artifact> {
        &self.artifacts
    }

    pub fn tombstones(&self) -> &BTreeMap<String, Tombstone> {
        &self.tombstones
    }

    pub fn conflicts(&self) -> &[ConflictRecord] {
        &self.conflicts
    }

    pub fn pending_conflicts(&self) -> usize {
        self.conflicts
            .iter()
            .filter(|conflict| conflict.status == ConflictStatus::Pending)
            .count()
    }

    pub fn load_warnings(&self) -> &[SkippedFile] {
        &self.load_warnings
    }

    /// Persist the store deterministically.
    pub fn save(&self) -> Result<()> {
        fs::create_dir_all(&self.dir)
            .with_context(|| format!("cannot create {}", self.dir.display()))?;
        write_json_atomic(&self.dir.join(ARTIFACTS_FILE), &self.artifacts)?;
        write_json_atomic(&self.dir.join(TOMBSTONES_FILE), &self.tombstones)?;
        write_json_atomic(&self.dir.join(STATE_FILE), &self.state)?;
        let conflicts = ConflictsFile {
            schema: CONFLICTS_SCHEMA.to_string(),
            conflicts: self.conflicts.clone(),
        };
        write_json_atomic(&self.dir.join(CONFLICTS_FILE), &conflicts)?;
        Ok(())
    }

    /// Create or update one artifact from a local edit. Returns the new
    /// revision when content changed, `None` when it was identical.
    pub fn put_local(
        &mut self,
        kind: ArtifactKind,
        id: impl Into<String>,
        payload: Value,
        now: u64,
    ) -> Option<String> {
        let id = id.into();
        let payload = normalize_payload(payload);
        let revision = artifact_revision(kind, &id, &payload);
        if let Some(existing) = self.artifacts.get(&id)
            && existing.revision == revision
            && existing.kind == kind
        {
            return None;
        }
        let previous = self.artifacts.get(&id).cloned();
        let tombstone_version = self.tombstones.get(&id).map_or(0, |t| t.version);
        let version = previous
            .as_ref()
            .map_or(0, |artifact| artifact.version)
            .max(tombstone_version)
            + 1;
        let base = if previous.is_some() && tombstone_version < version {
            previous.as_ref().map(|artifact| artifact.revision.clone())
        } else {
            None
        };
        let artifact = Artifact::new(id.clone(), kind, payload, base, version, now);
        self.artifacts.insert(id, artifact);
        Some(revision)
    }

    /// Forget an artifact locally: remove it and record a tombstone whose
    /// version dominates every copy this machine has seen.
    pub fn forget_local(&mut self, id: &str, now: u64) -> Option<Tombstone> {
        let artifact = self.artifacts.remove(id);
        let existing = self.tombstones.get(id).cloned();
        let kind = artifact
            .as_ref()
            .map(|artifact| artifact.kind)
            .or_else(|| existing.as_ref().map(|tombstone| tombstone.kind))
            .or_else(|| ArtifactKind::from_id(id))?;
        let prior_version = artifact
            .as_ref()
            .map_or(0, |artifact| artifact.version)
            .max(existing.as_ref().map_or(0, |tombstone| tombstone.version));
        let tombstone = Tombstone {
            id: id.to_string(),
            kind,
            version: prior_version.saturating_add(1),
            deleted_at: now,
            device: self.device.clone(),
        };
        self.tombstones.insert(id.to_string(), tombstone.clone());
        // A local deletion closes any pending edit conflict for that artifact.
        for conflict in &mut self.conflicts {
            if conflict.id == id && conflict.status == ConflictStatus::Pending {
                conflict.status = ConflictStatus::Resolved;
                conflict.resolution = Some(ResolutionRecord {
                    strategy: ResolutionStrategy::Local,
                    resolved_at: now,
                    resulting_revision: String::new(),
                    keep_both_id: None,
                });
                self.state.resolved_conflicts = self.state.resolved_conflicts.saturating_add(1);
            }
        }
        Some(tombstone)
    }

    /// Build and write the local unified profile manifest without publishing it.
    pub fn write_profile(&mut self, now: u64) -> Result<ProfileManifest> {
        let generation = self.state.generation.max(1);
        let manifest = ProfileManifest::new(
            generation,
            self.device.clone(),
            now,
            self.artifacts.clone(),
            self.tombstones.clone(),
            &self.state.skipped,
        );
        write_json_atomic(&self.dir.join(PROFILE_FILE), &manifest)?;
        Ok(manifest)
    }

    /// Build the manifest to publish/push. Advances the local generation and
    /// records synced base revisions for non-conflicted entries.
    pub fn push_manifest(&mut self, now: u64) -> ProfileManifest {
        let generation = self
            .state
            .generation
            .max(self.state.known_remote_generation)
            .saturating_add(1)
            .max(1);
        let manifest = ProfileManifest::new(
            generation,
            self.device.clone(),
            now,
            self.artifacts.clone(),
            self.tombstones.clone(),
            &self.state.skipped,
        );
        self.state.generation = generation;
        self.state.last_sync_at = Some(now);
        if let Ok(hash) = manifest.hash() {
            self.state.last_manifest_hash = Some(hash);
        }
        manifest
    }

    /// Apply a remote manifest/snapshot. Never overwrites a divergent local
    /// edit: both sides are kept and a conflict record is stored instead.
    pub fn apply_manifest(&mut self, remote: &ProfileManifest, now: u64) -> Result<ApplyOutcome> {
        remote.verify()?;
        let remote_hash = remote.hash()?;
        let mut outcome = ApplyOutcome {
            changed: false,
            generation: 0,
            manifest_hash: remote_hash.clone(),
            applied: 0,
            tombstoned: 0,
            conflicts_added: 0,
            conflicts_pending: 0,
            suppressed_by_tombstone: 0,
        };

        // 1. Tombstones from the remote dominate older/equal local artifacts.
        for (id, remote_tombstone) in &remote.tombstones {
            let local_tombstone = self.tombstones.get(id).cloned();
            let winner = match local_tombstone {
                Some(local) if !tombstone_newer(remote_tombstone, &local) => local,
                _ => remote_tombstone.clone(),
            };
            if self.tombstones.get(id) != Some(&winner) {
                self.tombstones.insert(id.clone(), winner.clone());
                outcome.changed = true;
            }
            if let Some(local) = self.artifacts.get(id).cloned()
                && winner.dominates(&local)
            {
                self.artifacts.remove(id);
                self.retire_pending_conflict_for_tombstone(id, now);
                outcome.tombstoned += 1;
                outcome.changed = true;
            }
        }

        // 2. Merge remote entries with revision/ancestry conflict detection.
        for (id, remote_artifact) in &remote.entries {
            if let Some(tombstone) = self.tombstones.get(id).cloned()
                && tombstone.dominates(remote_artifact)
            {
                outcome.suppressed_by_tombstone += 1;
                continue;
            }
            match self.artifacts.get(id).cloned() {
                None => {
                    // Local absence without a dominating tombstone: adopt remote.
                    self.artifacts.insert(id.clone(), remote_artifact.clone());
                    outcome.applied += 1;
                    outcome.changed = true;
                }
                Some(local) => {
                    if local.revision == remote_artifact.revision {
                        // Same content, maybe different metadata version.
                        if remote_artifact.version > local.version {
                            let mut merged = local;
                            merged.version = remote_artifact.version;
                            merged.base = remote_artifact.base.clone();
                            self.artifacts.insert(id.clone(), merged);
                        }
                        continue;
                    }
                    match classify_edit(&local, remote_artifact) {
                        EditRelation::RemoteFastForward => {
                            self.artifacts.insert(id.clone(), remote_artifact.clone());
                            outcome.applied += 1;
                            outcome.changed = true;
                        }
                        EditRelation::LocalNewer => {
                            // Local edit is the newer descendant; keep it for push.
                        }
                        EditRelation::Divergent => {
                            if self.record_conflict(&local, remote_artifact, now) {
                                outcome.conflicts_added += 1;
                                outcome.changed = true;
                            }
                        }
                    }
                }
            }
        }

        // 3. Advance the cursor even when conflicts remain so replay of the same
        // manifest is idempotent and does not re-report the same conflict.
        self.state.known_remote_generation =
            self.state.known_remote_generation.max(remote.generation);
        self.state.generation = self.state.generation.max(remote.generation);
        self.state.last_sync_at = Some(now);
        self.state.last_manifest_hash = Some(remote_hash.clone());
        outcome.generation = self.state.generation;
        outcome.conflicts_pending = self.pending_conflicts() as u64;
        self.save()?;
        Ok(outcome)
    }

    fn retire_pending_conflict_for_tombstone(&mut self, id: &str, now: u64) {
        for conflict in &mut self.conflicts {
            if conflict.id == id && conflict.status == ConflictStatus::Pending {
                conflict.status = ConflictStatus::Resolved;
                conflict.resolution = Some(ResolutionRecord {
                    strategy: ResolutionStrategy::Local,
                    resolved_at: now,
                    resulting_revision: String::new(),
                    keep_both_id: None,
                });
                self.state.resolved_conflicts = self.state.resolved_conflicts.saturating_add(1);
            }
        }
    }

    /// Store or refresh a pending conflict for `id`. Returns true only when a
    /// new/changed conflict record was written, so replay counts stay zero.
    fn record_conflict(&mut self, local: &Artifact, remote: &Artifact, now: u64) -> bool {
        if let Some(existing) = self
            .conflicts
            .iter_mut()
            .find(|conflict| conflict.id == local.id && conflict.status == ConflictStatus::Pending)
        {
            if existing.local.revision == local.revision
                && existing.remote.revision == remote.revision
            {
                return false;
            }
            existing.kind = local.kind;
            existing.base_revision = common_base(local, remote);
            existing.local = local.clone();
            existing.remote = remote.clone();
            existing.detected_at = now;
            return true;
        }
        self.conflicts.push(ConflictRecord {
            id: local.id.clone(),
            kind: local.kind,
            base_revision: common_base(local, remote),
            local: local.clone(),
            remote: remote.clone(),
            detected_at: now,
            status: ConflictStatus::Pending,
            resolution: None,
        });
        true
    }

    /// Resolve one pending conflict explicitly. Both versions stay in the stored
    /// conflict record; `keep-both` also materializes the remote copy under a
    /// deterministic sibling id.
    pub fn resolve_conflict(
        &mut self,
        id: &str,
        strategy: ResolutionStrategy,
        now: u64,
    ) -> Result<Option<ResolutionOutcome>> {
        let Some(index) = self
            .conflicts
            .iter()
            .rposition(|conflict| conflict.id == id && conflict.status == ConflictStatus::Pending)
        else {
            return Ok(None);
        };
        let mut record = self.conflicts[index].clone();
        record.status = ConflictStatus::Resolved;
        let max_version = self
            .artifacts
            .get(id)
            .map_or(0, |artifact| artifact.version)
            .max(record.local.version)
            .max(record.remote.version)
            .max(
                self.tombstones
                    .get(id)
                    .map_or(0, |tombstone| tombstone.version),
            );
        let keep_both_id = match strategy {
            ResolutionStrategy::Local => {
                let mut local = self
                    .artifacts
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| record.local.clone());
                local.version = max_version.saturating_add(1);
                local.updated_at = now;
                // Explicitly remove any local tombstone shadowing a chosen body.
                self.tombstones.remove(id);
                self.artifacts.insert(id.to_string(), local.clone());
                record.resolution = Some(ResolutionRecord {
                    strategy,
                    resolved_at: now,
                    resulting_revision: local.revision.clone(),
                    keep_both_id: None,
                });
                None
            }
            ResolutionStrategy::Remote => {
                self.tombstones.remove(id);
                let mut remote = record.remote.clone();
                remote.version = max_version.saturating_add(1);
                remote.updated_at = now;
                remote.base = None;
                self.artifacts.insert(id.to_string(), remote.clone());
                record.resolution = Some(ResolutionRecord {
                    strategy,
                    resolved_at: now,
                    resulting_revision: remote.revision.clone(),
                    keep_both_id: None,
                });
                None
            }
            ResolutionStrategy::KeepBoth => {
                self.tombstones.remove(id);
                let mut local = self
                    .artifacts
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| record.local.clone());
                local.version = max_version.saturating_add(1);
                local.updated_at = now;
                self.artifacts.insert(id.to_string(), local.clone());
                let short: String = record.remote.revision.chars().take(12).collect();
                let mut sibling_id = format!("{id}#conflict-{short}");
                let mut suffix = 1_u32;
                while self.artifacts.contains_key(&sibling_id)
                    && self
                        .artifacts
                        .get(&sibling_id)
                        .is_some_and(|existing| existing.revision != record.remote.revision)
                {
                    suffix += 1;
                    sibling_id = format!("{id}#conflict-{short}-{suffix}");
                }
                let sibling = Artifact::new(
                    sibling_id.clone(),
                    record.remote.kind,
                    record.remote.payload.clone(),
                    None,
                    max_version.saturating_add(1),
                    now,
                );
                self.artifacts.insert(sibling_id.clone(), sibling);
                record.resolution = Some(ResolutionRecord {
                    strategy,
                    resolved_at: now,
                    resulting_revision: local.revision.clone(),
                    keep_both_id: Some(sibling_id.clone()),
                });
                Some(sibling_id)
            }
        };
        self.conflicts[index] = record;
        self.state.resolved_conflicts = self.state.resolved_conflicts.saturating_add(1);
        self.save()?;
        Ok(Some(ResolutionOutcome {
            id: id.to_string(),
            strategy,
            resulting_revision: self.conflicts[index]
                .resolution
                .as_ref()
                .map(|resolution| resolution.resulting_revision.clone())
                .unwrap_or_default(),
            keep_both_id,
            conflicts_pending: self.pending_conflicts() as u64,
        }))
    }

    /// Resolve every pending conflict with one strategy. Returns how many were
    /// resolved.
    pub fn resolve_all(
        &mut self,
        strategy: ResolutionStrategy,
        now: u64,
    ) -> Result<Vec<ResolutionOutcome>> {
        let ids: Vec<String> = self
            .conflicts
            .iter()
            .filter(|conflict| conflict.status == ConflictStatus::Pending)
            .map(|conflict| conflict.id.clone())
            .collect();
        let mut outcomes = Vec::new();
        for (index, id) in ids.iter().enumerate() {
            let stamp = now.saturating_add(index as u64);
            if let Some(outcome) = self.resolve_conflict(id, strategy, stamp)? {
                outcomes.push(outcome);
            }
        }
        Ok(outcomes)
    }

    /// Scan local sources and fold healthy artifacts into the store. Missing
    /// sources are ignored; malformed files are recorded in `state.skipped` and
    /// never abort the healthy items. Deletions observed in a fully scanned
    /// source become tombstones.
    pub fn refresh_from_scan(&mut self, inputs: &ScanInputs, now: u64) -> ScanSummary {
        let scan = scan_sources(inputs);
        for item in &scan.items {
            let _ = self.put_local(item.kind, item.id.clone(), item.payload.clone(), now);
        }
        let mut tombstoned = 0_u64;
        for kind in &scan.complete_kinds {
            let previous = self
                .state
                .scan_ids
                .get(kind.as_str())
                .cloned()
                .unwrap_or_default();
            for id in previous {
                if !scan.seen.contains(&id)
                    && self
                        .artifacts
                        .get(&id)
                        .is_some_and(|artifact| artifact.kind == *kind)
                    && self.forget_local(&id, now).is_some()
                {
                    tombstoned += 1;
                }
            }
            let mut seen_kind: Vec<String> = scan
                .seen
                .iter()
                .filter(|id| ArtifactKind::from_id(id) == Some(*kind))
                .cloned()
                .collect();
            seen_kind.sort();
            self.state
                .scan_ids
                .insert(kind.as_str().to_string(), seen_kind);
        }
        self.state.skipped = scan.skipped.clone();
        self.state.last_sync_at = Some(now);
        let _ = self.save();
        ScanSummary {
            scanned: scan.items.len() as u64,
            skipped: scan.skipped.len() as u64,
            tombstoned,
            coverage: scan.coverage,
            skipped_files: scan.skipped,
        }
    }

    /// Deep diagnostic summary for `mn sync status` / `mn sync doctor`.
    pub fn summary(&self) -> OfflineSummary {
        let profile_coverage = fs::read(self.dir.join(PROFILE_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<ProfileManifest>(&bytes).ok())
            .map(|profile| profile.coverage);
        OfflineSummary {
            artifacts: self.artifacts.len() as u64,
            tombstones: self.tombstones.len() as u64,
            conflicts_pending: self.pending_conflicts() as u64,
            conflicts_resolved: self.state.resolved_conflicts,
            last_sync_at: self.state.last_sync_at,
            generation: self.state.generation,
            last_manifest_hash: self.state.last_manifest_hash.clone(),
            skipped: self.state.skipped.clone(),
            coverage: profile_coverage,
        }
    }

    /// Tombstone ids carried into the encrypted manifest layer.
    pub fn tombstone_ids(&self) -> Vec<String> {
        self.tombstones.keys().cloned().collect()
    }
}

/// Outcome of a local scan.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScanSummary {
    pub scanned: u64,
    pub skipped: u64,
    pub tombstoned: u64,
    pub coverage: Coverage,
    pub skipped_files: Vec<SkippedFile>,
}

enum EditRelation {
    RemoteFastForward,
    LocalNewer,
    Divergent,
}

/// Compare local and remote copies with identical ids but different revisions.
/// A fast-forward is allowed only along a known ancestry edge; everything else
/// with divergent content is a conflict (never a silent overwrite).
fn classify_edit(local: &Artifact, remote: &Artifact) -> EditRelation {
    if remote.base.as_deref() == Some(local.revision.as_str()) {
        return EditRelation::RemoteFastForward;
    }
    if local.base.as_deref() == Some(remote.revision.as_str()) {
        return EditRelation::LocalNewer;
    }
    EditRelation::Divergent
}

fn common_base(local: &Artifact, remote: &Artifact) -> Option<String> {
    match (&local.base, &remote.base) {
        (Some(left), Some(right)) if left == right => Some(left.clone()),
        (None, None) => None,
        _ => local.base.clone().or_else(|| remote.base.clone()),
    }
}

fn normalize_payload(payload: Value) -> Value {
    // Round-trip through canonical JSON so persisted payloads are independent
    // of map insertion order.
    serde_json::from_str(&canonical_json(&payload)).unwrap_or(Value::Null)
}

/// Local sources scanned into the unified profile.
#[derive(Debug, Clone, Default)]
pub struct ScanInputs {
    pub home: PathBuf,
    pub workspace: Option<PathBuf>,
    pub vault: Option<PathBuf>,
    pub graph: Option<PathBuf>,
}

/// One healthy artifact discovered by a local scan.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScannedItem {
    pub id: String,
    pub kind: ArtifactKind,
    pub payload: Value,
}

#[derive(Debug, Clone, Default)]
pub struct ScanResult {
    pub items: Vec<ScannedItem>,
    pub skipped: Vec<SkippedFile>,
    pub seen: BTreeSet<String>,
    pub complete_kinds: BTreeSet<ArtifactKind>,
    pub coverage: Coverage,
}

/// Scan local sources. Every source is independent: a malformed session file,
/// an unreadable goal record or a broken graph database is recorded as skipped
/// while the other healthy artifacts are still returned.
pub fn scan_sources(inputs: &ScanInputs) -> ScanResult {
    let mut result = ScanResult::default();

    scan_sessions(inputs, &mut result);
    scan_goals(inputs, &mut result);
    scan_checkpoints(inputs, &mut result);
    scan_plan_docs(inputs, &mut result);
    scan_graph(inputs, &mut result);
    scan_vault(inputs, &mut result);

    result.skipped.sort();
    result.skipped.dedup();
    let temp: Vec<Artifact> = result
        .items
        .iter()
        .map(|item| Artifact::new(item.id.clone(), item.kind, item.payload.clone(), None, 0, 0))
        .collect();
    result.coverage = Coverage::from_artifacts(temp.iter(), &result.skipped);
    result
}

fn push_item(result: &mut ScanResult, id: String, kind: ArtifactKind, payload: Value) {
    if !result.seen.insert(id.clone()) {
        return;
    }
    result.items.push(ScannedItem {
        id,
        kind,
        payload: normalize_payload(payload),
    });
}

fn skip_file(result: &mut ScanResult, kind: ArtifactKind, path: &Path, reason: impl Into<String>) {
    result.skipped.push(SkippedFile {
        kind: kind.as_str().to_string(),
        path: display_relative(path),
        reason: reason.into(),
    });
}

fn display_relative(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string())
}

fn sorted_dir_entries(dir: &Path) -> Option<Vec<fs::DirEntry>> {
    let read = fs::read_dir(dir).ok()?;
    let mut entries: Vec<fs::DirEntry> = read.filter_map(|entry| entry.ok()).collect();
    entries.sort_by_key(|left| left.path());
    Some(entries)
}

fn scan_sessions(inputs: &ScanInputs, result: &mut ScanResult) {
    let dir = inputs.home.join("sessions");
    let Some(entries) = sorted_dir_entries(&dir) else {
        return;
    };
    result.complete_kinds.insert(ArtifactKind::Session);
    for entry in entries {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !file_name.ends_with(".jsonl") || file_name.ends_with("-rewind.jsonl") {
            continue;
        }
        let Some(stem) = file_name.strip_suffix(".jsonl") else {
            continue;
        };
        let id = format!("session:{stem}");
        // A malformed file is still "seen": it must not be tombstoned.
        result.seen.insert(id.clone());
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                skip_file(
                    result,
                    ArtifactKind::Session,
                    &path,
                    format!("unreadable: {error}"),
                );
                continue;
            }
        };
        let text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => {
                skip_file(result, ArtifactKind::Session, &path, "not valid UTF-8");
                continue;
            }
        };
        let mut lines = Vec::new();
        let mut malformed = None;
        for (number, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(line) {
                Ok(value) => lines.push(value),
                Err(error) => {
                    malformed = Some(format!("line {}: {error}", number + 1));
                    break;
                }
            }
        }
        if let Some(reason) = malformed {
            skip_file(result, ArtifactKind::Session, &path, reason);
            continue;
        }
        let transcript = Value::Array(lines.clone());
        let transcript_hash = blake3::hash(canonical_json(&transcript).as_bytes())
            .to_hex()
            .to_string();
        let header = lines.first().cloned().unwrap_or(Value::Null);
        let payload = json!({
            "id": stem,
            "lines": lines.len(),
            "transcript_hash": transcript_hash,
            "header": header,
        });
        result.items.push(ScannedItem {
            id,
            kind: ArtifactKind::Session,
            payload: normalize_payload(payload),
        });
    }
}

fn scan_goals(inputs: &ScanInputs, result: &mut ScanResult) {
    let dir = inputs.home.join("goals");
    let Some(entries) = sorted_dir_entries(&dir) else {
        return;
    };
    result.complete_kinds.insert(ArtifactKind::Goal);
    result.complete_kinds.insert(ArtifactKind::Plan);
    for entry in entries {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let goal_id = format!("goal:{stem}");
        let plan_id = format!("plan:{stem}");
        let value = match fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        {
            Some(value) if value.is_object() => value,
            _ => {
                // Preserve prior ids for a malformed record so it is not
                // mistaken for a deletion.
                result.seen.insert(goal_id);
                result.seen.insert(plan_id);
                skip_file(
                    result,
                    ArtifactKind::Goal,
                    &path,
                    "malformed goal/plan JSON",
                );
                continue;
            }
        };
        if let Some(goal) = value.get("goal").filter(|goal| !goal.is_null()) {
            push_item(result, goal_id, ArtifactKind::Goal, goal.clone());
        }
        if let Some(plan) = value.get("plan").filter(|plan| !plan.is_null()) {
            push_item(result, plan_id, ArtifactKind::Plan, plan.clone());
        }
    }
}

fn scan_checkpoints(inputs: &ScanInputs, result: &mut ScanResult) {
    let dir = inputs.home.join("checkpoints");
    let Some(sessions) = sorted_dir_entries(&dir) else {
        return;
    };
    result.complete_kinds.insert(ArtifactKind::Checkpoint);
    for session in sessions {
        let session_path = session.path();
        if !session_path.is_dir() {
            continue;
        }
        let Some(session_name) = session_path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        let Some(files) = sorted_dir_entries(&session_path) else {
            continue;
        };
        for file in files {
            let path = file.path();
            if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if stem == "cursor" {
                continue;
            }
            let id = format!("checkpoint:{session_name}/{stem}");
            result.seen.insert(id.clone());
            match fs::read_to_string(&path)
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            {
                Some(value) => result.items.push(ScannedItem {
                    id,
                    kind: ArtifactKind::Checkpoint,
                    payload: normalize_payload(json!({
                        "session": session_name,
                        "seq": stem,
                        "metadata": value,
                    })),
                }),
                None => skip_file(
                    result,
                    ArtifactKind::Checkpoint,
                    &path,
                    "malformed checkpoint JSON",
                ),
            }
        }
    }
}

fn scan_plan_docs(inputs: &ScanInputs, result: &mut ScanResult) {
    let Some(workspace) = &inputs.workspace else {
        return;
    };
    let mut saw_dir = false;
    for (dir, prefix) in [
        (workspace.join(".memnoth").join("plans"), ".memnoth/plans"),
        (workspace.join("plans"), "plans"),
    ] {
        let Some(entries) = sorted_dir_entries(&dir) else {
            continue;
        };
        saw_dir = true;
        for entry in entries {
            let path = entry.path();
            if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let rel = format!("{prefix}/{file_name}");
            let id = format!("plan_doc:{rel}");
            result.seen.insert(id.clone());
            match fs::read(&path) {
                Ok(bytes) => {
                    let digest = blake3::hash(&bytes).to_hex().to_string();
                    result.items.push(ScannedItem {
                        id,
                        kind: ArtifactKind::Plan,
                        payload: normalize_payload(json!({
                            "path": rel,
                            "bytes": bytes.len(),
                            "hash": digest,
                        })),
                    });
                }
                Err(error) => skip_file(
                    result,
                    ArtifactKind::Plan,
                    &path,
                    format!("unreadable: {error}"),
                ),
            }
        }
    }
    if saw_dir {
        result.complete_kinds.insert(ArtifactKind::Plan);
    }
}

fn scan_graph(inputs: &ScanInputs, result: &mut ScanResult) {
    let Some(graph) = &inputs.graph else {
        return;
    };
    if !graph.is_file() {
        return;
    }
    let connection = match rusqlite::Connection::open_with_flags(
        graph,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) {
        Ok(connection) => connection,
        Err(error) => {
            skip_file(
                result,
                ArtifactKind::Graph,
                graph,
                format!("cannot open: {error}"),
            );
            return;
        }
    };
    let mut tables: Vec<String> = Vec::new();
    if let Ok(mut stmt) =
        connection.prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        && let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0))
    {
        for row in rows.flatten() {
            tables.push(row);
        }
    }
    let symbols: i64 = connection
        .query_row("SELECT COUNT(*) FROM symbols", [], |row| row.get(0))
        .unwrap_or(0);
    result.complete_kinds.insert(ArtifactKind::Graph);
    push_item(
        result,
        "graph:metadata".to_string(),
        ArtifactKind::Graph,
        json!({
            "symbols": symbols.max(0),
            "tables": tables,
        }),
    );
}

fn scan_vault(inputs: &ScanInputs, result: &mut ScanResult) {
    let Some(vault) = &inputs.vault else {
        return;
    };
    if !vault.is_file() {
        return;
    }
    let connection = match rusqlite::Connection::open_with_flags(
        vault,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) {
        Ok(connection) => connection,
        Err(error) => {
            skip_file(
                result,
                ArtifactKind::Vault,
                vault,
                format!("cannot open: {error}"),
            );
            return;
        }
    };
    let has_observations: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='observations')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if !has_observations {
        result.complete_kinds.insert(ArtifactKind::Vault);
        return;
    }
    // Current vaults carry forgotten_at; older ones may not.
    let has_forgotten: bool = connection
        .prepare("SELECT forgotten_at FROM observations LIMIT 0")
        .is_ok();
    let sql = if has_forgotten {
        "SELECT e.kind, e.name, o.content, o.kind, o.content_hash, o.valid_from, o.valid_to
           FROM observations o JOIN entities e ON e.id = o.entity_id
          WHERE o.forgotten_at IS NULL
          ORDER BY e.name, o.valid_from, o.content"
    } else {
        "SELECT e.kind, e.name, o.content, o.kind, o.content_hash, o.valid_from, o.valid_to
           FROM observations o JOIN entities e ON e.id = o.entity_id
          ORDER BY e.name, o.valid_from, o.content"
    };
    let mut statement = match connection.prepare(sql) {
        Ok(statement) => statement,
        Err(error) => {
            skip_file(
                result,
                ArtifactKind::Vault,
                vault,
                format!("query failed: {error}"),
            );
            return;
        }
    };
    let rows = match statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, i64>(5)?,
            row.get::<_, Option<i64>>(6)?,
        ))
    }) {
        Ok(rows) => rows,
        Err(error) => {
            skip_file(
                result,
                ArtifactKind::Vault,
                vault,
                format!("query failed: {error}"),
            );
            return;
        }
    };
    result.complete_kinds.insert(ArtifactKind::Vault);
    for row in rows.flatten() {
        let (entity_kind, entity, content, obs_kind, content_hash, valid_from, valid_to) = row;
        let hash = content_hash.unwrap_or_else(|| {
            blake3::hash(format!("{entity}\0{content}\0{valid_from}").as_bytes())
                .to_hex()
                .to_string()
        });
        let short: String = hash.chars().take(16).collect();
        let id = format!("vault:belief:{entity_kind}:{entity}:{valid_from}:{short}");
        push_item(
            result,
            id,
            ArtifactKind::Vault,
            json!({
                "entity": entity,
                "entity_kind": entity_kind,
                "observation_kind": obs_kind,
                "content": content,
                "valid_from": valid_from,
                "valid_to": valid_to,
            }),
        );
    }
}

fn load_json_or_default<T: serde::de::DeserializeOwned + Default>(
    path: &Path,
    label: &str,
    warnings: &mut Vec<SkippedFile>,
) -> Result<T> {
    match fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<T>(&bytes) {
            Ok(value) => Ok(value),
            Err(_) => {
                let corrupt = path.with_extension("corrupt");
                let _ = fs::copy(path, &corrupt);
                warnings.push(SkippedFile {
                    kind: "state".to_string(),
                    path: label.to_string(),
                    reason: "malformed local sync file skipped".to_string(),
                });
                Ok(T::default())
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
    }
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let parent = path.parent().context("path has no parent")?;
    fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    let bytes = canonical_bytes(value)?;
    let temp = parent.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
    {
        use std::io::Write;
        let mut file =
            fs::File::create(&temp).with_context(|| format!("cannot create {}", temp.display()))?;
        file.write_all(&bytes)
            .with_context(|| format!("cannot write {}", temp.display()))?;
        file.sync_all()
            .with_context(|| format!("cannot sync {}", temp.display()))?;
    }
    if path.exists() {
        fs::remove_file(path).with_context(|| format!("cannot replace {}", path.display()))?;
    }
    fs::rename(&temp, path).with_context(|| format!("cannot install {}", path.display()))?;
    Ok(())
}

/// Read tombstone ids persisted in the offline store directory for the
/// encrypted manifest layer. Missing/corrupt files yield an empty list.
pub fn load_tombstone_ids(dir: &Path) -> Vec<String> {
    let path = dir.join(TOMBSTONES_FILE);
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<BTreeMap<String, Tombstone>>(&bytes).ok())
        .map(|tombstones| tombstones.into_keys().collect())
        .unwrap_or_default()
}

/// Absorb remote encrypted-manifest tombstone ids into the offline store so a
/// later restore/apply cannot resurrect a removed artifact. Ids are parsed for
/// their artifact kind; unknown ids are still retained as vault tombstones.
pub fn absorb_remote_tombstone_ids(dir: &Path, ids: &[String], generation: u64) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut store = Store::open(dir, "remote")?;
    let mut changed = false;
    for id in ids {
        let normalized = id.strip_prefix("tombstone:").unwrap_or(id);
        let kind = ArtifactKind::from_id(normalized).unwrap_or(ArtifactKind::Vault);
        let existing = store.tombstones.get(normalized).cloned();
        let version = existing
            .as_ref()
            .map_or(generation.max(1), |tombstone| tombstone.version)
            .max(generation.max(1));
        if existing
            .as_ref()
            .is_some_and(|tombstone| tombstone.version >= version)
        {
            continue;
        }
        store.tombstones.insert(
            normalized.to_string(),
            Tombstone {
                id: normalized.to_string(),
                kind,
                version,
                deleted_at: generation,
                device: "remote".to_string(),
            },
        );
        if let Some(local) = store.artifacts.get(normalized).cloned()
            && store
                .tombstones
                .get(normalized)
                .is_some_and(|tombstone| tombstone.dominates(&local))
        {
            store.artifacts.remove(normalized);
        }
        changed = true;
    }
    if changed {
        store.save()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artifact(
        id: &str,
        kind: ArtifactKind,
        content: &str,
        base: Option<&str>,
        version: u64,
    ) -> Artifact {
        Artifact::new(
            id,
            kind,
            json!({"content": content}),
            base.map(str::to_string),
            version,
            100,
        )
    }

    #[test]
    fn canonical_json_sorts_nested_keys_and_revision_is_stable() {
        let left = json!({"b": 1, "a": {"z": true, "y": [2, 1]}});
        let right: Value = serde_json::from_str(r#"{"a":{"y":[2,1],"z":true},"b":1}"#).unwrap();
        assert_eq!(canonical_json(&left), canonical_json(&right));
        let first = artifact_revision(ArtifactKind::Plan, "plan:s", &left);
        let second = artifact_revision(ArtifactKind::Plan, "plan:s", &right);
        assert_eq!(first, second);
        let other = artifact_revision(ArtifactKind::Goal, "plan:s", &left);
        assert_ne!(first, other);
    }

    #[test]
    fn tombstone_forget_blocks_restore_and_replay() {
        let dir = tempfile::tempdir().unwrap();
        let mut local = Store::open(dir.path().join("local"), "laptop").unwrap();
        local.put_local(
            ArtifactKind::Goal,
            "goal:alpha",
            json!({"condition": "ship"}),
            1,
        );
        local.save().unwrap();
        let snapshot = local.push_manifest(2);
        snapshot.verify().unwrap();
        assert!(snapshot.tombstones.is_empty());

        // Remote receives the artifact.
        let mut remote = Store::open(dir.path().join("remote"), "desktop").unwrap();
        let applied = remote.apply_manifest(&snapshot, 3).unwrap();
        assert_eq!(applied.applied, 1);
        assert!(remote.artifacts().contains_key("goal:alpha"));

        // Local forgets it; push carries a tombstone.
        let tombstone = local.forget_local("goal:alpha", 4).unwrap();
        assert_eq!(tombstone.version, 2);
        assert!(!local.artifacts().contains_key("goal:alpha"));
        let forgot_manifest = local.push_manifest(5);
        assert_eq!(forgot_manifest.tombstones.len(), 1);
        assert!(
            forgot_manifest
                .tombstone_ids()
                .contains(&"goal:alpha".to_string())
        );

        // Applying the tombstone manifest on remote deletes it and a replay of
        // the older snapshot cannot resurrect it.
        let outcome = remote.apply_manifest(&forgot_manifest, 6).unwrap();
        assert_eq!(outcome.tombstoned, 1);
        assert!(!remote.artifacts().contains_key("goal:alpha"));
        let replay = remote.apply_manifest(&snapshot, 7).unwrap();
        assert_eq!(replay.applied, 0);
        assert_eq!(replay.suppressed_by_tombstone, 1);
        assert!(!remote.artifacts().contains_key("goal:alpha"));

        // A stale local restore snapshot applied to remote also stays dead.
        let replay_again = remote.apply_manifest(&snapshot, 8).unwrap();
        assert_eq!(replay_again.suppressed_by_tombstone, 1);
    }

    #[test]
    fn divergent_edits_create_conflict_and_keep_both_versions() {
        let dir = tempfile::tempdir().unwrap();
        let mut local = Store::open(dir.path().join("a"), "laptop").unwrap();
        local.put_local(ArtifactKind::Plan, "plan:s", json!({"steps": ["one"]}), 1);
        let base_manifest = local.push_manifest(2);

        let mut remote = Store::open(dir.path().join("b"), "desktop").unwrap();
        remote.apply_manifest(&base_manifest, 3).unwrap();
        let base_rev = remote.artifacts()["plan:s"].revision.clone();

        // Both sides edit the same base differently.
        local.put_local(ArtifactKind::Plan, "plan:s", json!({"steps": ["local"]}), 4);
        let local_rev = local.artifacts()["plan:s"].revision.clone();
        let local_manifest = local.push_manifest(5);
        remote.put_local(
            ArtifactKind::Plan,
            "plan:s",
            json!({"steps": ["remote"]}),
            6,
        );
        let remote_rev = remote.artifacts()["plan:s"].revision.clone();
        assert_ne!(local_rev, base_rev);

        let outcome = remote.apply_manifest(&local_manifest, 7).unwrap();
        assert_eq!(outcome.conflicts_added, 1);
        assert_eq!(outcome.conflicts_pending, 1);
        assert_eq!(
            outcome.applied, 0,
            "divergent local edit is not overwritten"
        );
        assert_eq!(remote.artifacts()["plan:s"].revision, remote_rev);
        let conflict = remote
            .conflicts()
            .iter()
            .find(|conflict| conflict.status == ConflictStatus::Pending)
            .unwrap();
        assert_eq!(conflict.local.revision, remote_rev);
        assert_eq!(conflict.remote.revision, local_rev);
        assert_eq!(conflict.base_revision.as_deref(), Some(base_rev.as_str()));

        // Idempotent replay reports no new conflict.
        let replay = remote.apply_manifest(&local_manifest, 8).unwrap();
        assert_eq!(replay.conflicts_added, 0);
        assert_eq!(replay.conflicts_pending, 1);

        // Explicit keep-both resolution preserves both payloads.
        let resolved = remote
            .resolve_conflict("plan:s", ResolutionStrategy::KeepBoth, 9)
            .unwrap()
            .unwrap();
        let sibling = resolved.keep_both_id.clone().unwrap();
        assert_eq!(remote.pending_conflicts(), 0);
        assert!(remote.artifacts().contains_key("plan:s"));
        assert!(remote.artifacts().contains_key(&sibling));
        let mut payloads: Vec<String> = remote
            .artifacts()
            .values()
            .filter(|artifact| artifact.kind == ArtifactKind::Plan)
            .map(|artifact| canonical_json(&artifact.payload))
            .collect();
        payloads.sort();
        assert!(payloads.iter().any(|payload| payload.contains("local")));
        assert!(payloads.iter().any(|payload| payload.contains("remote")));
        let resolved_record = remote
            .conflicts()
            .iter()
            .find(|c| c.id == "plan:s")
            .unwrap();
        assert_eq!(resolved_record.status, ConflictStatus::Resolved);
        assert_eq!(
            resolved_record.resolution.as_ref().unwrap().strategy,
            ResolutionStrategy::KeepBoth
        );
    }

    #[test]
    fn conflict_resolution_local_and_remote_paths() {
        for strategy in [ResolutionStrategy::Local, ResolutionStrategy::Remote] {
            let dir = tempfile::tempdir().unwrap();
            let mut local = Store::open(dir.path().join("a"), "laptop").unwrap();
            local.put_local(
                ArtifactKind::Goal,
                "goal:x",
                json!({"condition": "base"}),
                1,
            );
            let base = local.push_manifest(2);
            let mut remote = Store::open(dir.path().join("b"), "desktop").unwrap();
            remote.apply_manifest(&base, 3).unwrap();
            local.put_local(
                ArtifactKind::Goal,
                "goal:x",
                json!({"condition": "local"}),
                4,
            );
            remote.put_local(
                ArtifactKind::Goal,
                "goal:x",
                json!({"condition": "remote"}),
                5,
            );
            let local_manifest = local.push_manifest(6);
            remote.apply_manifest(&local_manifest, 7).unwrap();
            assert_eq!(remote.pending_conflicts(), 1);
            let outcome = remote
                .resolve_conflict("goal:x", strategy, 8)
                .unwrap()
                .unwrap();
            assert_eq!(outcome.conflicts_pending, 0);
            let payload = canonical_json(&remote.artifacts()["goal:x"].payload);
            // `remote` is the store resolving the conflict, so `local` keeps
            // its own edit while `remote` takes the incoming manifest's edit.
            let expected = match strategy {
                ResolutionStrategy::Local => "remote",
                ResolutionStrategy::Remote => "local",
                ResolutionStrategy::KeepBoth => unreachable!(),
            };
            assert!(payload.contains(expected), "{strategy:?}: {payload}");
        }
    }

    #[test]
    fn fast_forward_remote_edit_applies_without_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let mut local = Store::open(dir.path().join("a"), "laptop").unwrap();
        local.put_local(ArtifactKind::Session, "session:s", json!({"lines": 1}), 1);
        let base = local.push_manifest(2);
        let mut remote = Store::open(dir.path().join("b"), "desktop").unwrap();
        remote.apply_manifest(&base, 3).unwrap();
        remote.put_local(ArtifactKind::Session, "session:s", json!({"lines": 2}), 4);
        let next = remote.push_manifest(5);
        let applied = local.apply_manifest(&next, 6).unwrap();
        assert_eq!(applied.conflicts_added, 0);
        assert_eq!(applied.applied, 1);
        assert_eq!(local.artifacts()["session:s"].payload, json!({"lines": 2}));
    }

    #[test]
    fn malformed_session_file_does_not_block_healthy_artifacts_or_tombstone() {
        let home = tempfile::tempdir().unwrap();
        let sessions = home.path().join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        fs::write(
            sessions.join("good.jsonl"),
            "{\"id\":\"good\",\"version\":1}\n{\"role\":\"user\"}\n",
        )
        .unwrap();
        fs::write(sessions.join("bad.jsonl"), "{not json\n").unwrap();
        let goals = home.path().join("goals");
        fs::create_dir_all(&goals).unwrap();
        fs::write(
            goals.join("good.json"),
            r#"{"goal":{"condition":"done","set_ms":1,"done":false},"plan":{"task":"t","steps":["a"],"created_ms":2}}"#,
        )
        .unwrap();
        fs::write(goals.join("broken.json"), "{broken").unwrap();

        let dir = home.path().join("state");
        let mut store = Store::open(&dir, "laptop").unwrap();
        let inputs = ScanInputs {
            home: home.path().to_path_buf(),
            ..ScanInputs::default()
        };
        let summary = store.refresh_from_scan(&inputs, 10);
        assert!(summary.skipped >= 2);
        assert_eq!(
            store.artifacts().len(),
            3,
            "healthy session + goal + plan survive"
        );
        assert!(store.artifacts().contains_key("session:good"));
        assert!(store.artifacts().contains_key("goal:good"));
        assert!(store.artifacts().contains_key("plan:good"));

        // Removing the healthy session deletes its artifact and records a tombstone.
        fs::remove_file(sessions.join("good.jsonl")).unwrap();
        let summary = store.refresh_from_scan(&inputs, 11);
        assert_eq!(summary.tombstoned, 1);
        assert!(!store.artifacts().contains_key("session:good"));
        assert!(store.tombstones().contains_key("session:good"));
        // The bad session file is still skipped and never blocks the goal.
        assert!(store.artifacts().contains_key("goal:good"));
        assert!(store.artifacts().contains_key("plan:good"));
    }

    #[test]
    fn profile_coverage_reports_every_kind_and_skipped_files() {
        let manifest = ProfileManifest::new(
            1,
            "dev",
            5,
            BTreeMap::from([
                (
                    "vault:a".to_string(),
                    artifact("vault:a", ArtifactKind::Vault, "a", None, 1),
                ),
                (
                    "graph:metadata".to_string(),
                    artifact("graph:metadata", ArtifactKind::Graph, "g", None, 1),
                ),
                (
                    "plan:s".to_string(),
                    artifact("plan:s", ArtifactKind::Plan, "p", None, 1),
                ),
                (
                    "goal:s".to_string(),
                    artifact("goal:s", ArtifactKind::Goal, "go", None, 1),
                ),
                (
                    "session:s".to_string(),
                    artifact("session:s", ArtifactKind::Session, "se", None, 1),
                ),
                (
                    "checkpoint:s/1".to_string(),
                    artifact("checkpoint:s/1", ArtifactKind::Checkpoint, "c", None, 1),
                ),
            ]),
            BTreeMap::new(),
            &[SkippedFile {
                kind: "session".into(),
                path: "bad.jsonl".into(),
                reason: "malformed".into(),
            }],
        );
        manifest.verify().unwrap();
        let coverage = manifest.coverage();
        assert_eq!(coverage.total, 6);
        assert_eq!(coverage.vault, 1);
        assert_eq!(coverage.graph, 1);
        assert_eq!(coverage.plan, 1);
        assert_eq!(coverage.goal, 1);
        assert_eq!(coverage.session, 1);
        assert_eq!(coverage.checkpoint, 1);
        assert_eq!(coverage.skipped.len(), 1);
        // Canonical bytes are stable across map insertion order.
        let bytes = manifest.canonical_bytes().unwrap();
        let reparsed: ProfileManifest = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(reparsed.canonical_bytes().unwrap(), bytes);
    }

    #[test]
    fn corrupt_manifest_is_refused_before_install() {
        let mut manifest = ProfileManifest::new(
            1,
            "dev",
            1,
            BTreeMap::from([(
                "plan:s".to_string(),
                artifact("plan:s", ArtifactKind::Plan, "p", None, 1),
            )]),
            BTreeMap::new(),
            &[],
        );
        manifest.entries.get_mut("plan:s").unwrap().payload = json!({"content": "tampered"});
        assert!(manifest.verify().is_err());
    }

    #[test]
    fn encrypted_tombstone_ids_are_absorbed_without_resurrection() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path(), "laptop").unwrap();
        store.put_local(
            ArtifactKind::Vault,
            "vault:belief:a",
            json!({"content": "x"}),
            1,
        );
        store.save().unwrap();
        assert_eq!(load_tombstone_ids(dir.path()), Vec::<String>::new());
        absorb_remote_tombstone_ids(dir.path(), &["vault:belief:a".to_string()], 4).unwrap();
        let reopened = Store::open(dir.path(), "laptop").unwrap();
        assert!(reopened.tombstones().contains_key("vault:belief:a"));
        assert!(!reopened.artifacts().contains_key("vault:belief:a"));
        assert_eq!(
            load_tombstone_ids(dir.path()),
            vec!["vault:belief:a".to_string()]
        );
    }
}
