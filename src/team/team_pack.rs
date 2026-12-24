//! Team context packs: the pure manifest core.
//!
//! A **context pack** is a named, versioned manifest of pinned references —
//! rules, skills, decisions and connections — scoped to a team and/or a
//! project. The manifest is pointers, not copies: each section carries the
//! source id and the hash of the content it pins, so a later slice can fetch
//! and verify the body from the store that owns it instead of trusting a
//! second copy inside the pack.
//!
//! Two rules hold for everything in this module:
//!
//! * **Membership never widens access.** A section is disclosed only when the
//!   viewer's grants cover the pack scope *and* the section's own scope. A
//!   grant on the section's project does not rescue a viewer outside the
//!   pack's team, and holding the pack grants does not rescue a section
//!   pinned to a project the viewer cannot access.
//! * **Deny wins.** An explicit deny of a section id beats every allow —
//!   pack scope, section scope, any grant — and is checked first, ahead of
//!   expiry and coverage.
//!
//! Skip reasons are data, not silence: [`trim_pack`] returns the disclosed
//! subset beside the skipped sections with a reason each, and
//! `offered == disclosed + skipped` always. Skipped entries carry only kind,
//! id and reason; a caller that renders a preview to an unauthorized viewer
//! must still show counts and reasons only, never the skipped ids.
//!
//! The pure core (building, trimming, projecting an export) does no I/O
//! and nothing here is wired to a verb, the TUI or the MCP surface yet.
//! [`build_pack`] validates and canonically orders a manifest,
//! [`ContextPack::validate`] re-checks any manifest (built or received),
//! [`trim_pack`] is the trim-before-disclosure step a later
//! apply/preview slice runs against the viewer's live grants, and
//! [`export_pack`] projects a trimmed pack into portable files (canonical
//! manifest JSON, an `AGENTS.md` rendering and a plain-text index) carrying
//! references and hashes only — never section bodies, and never a withheld
//! section's id. [`load_pack`] is the one read path: it loads an exported
//! manifest back from disk and verifies the manifest itself, but it does
//! not fetch section bodies — each loaded ref still carries the hash its
//! body must match when a later slice resolves it. [`write_export`] is
//! the publishing step — an exported file set is written into a directory
//! only as a whole, never overwriting differing content — and
//! [`verify_export_dir`] re-checks a written directory end to end.
//! [`plan_apply`] then resolves each disclosed section's body through a
//! caller-supplied lookup, verifies it against the pinned hash, and plans
//! (never performs) an apply; [`apply_pack`] proposes each planned body
//! through the engine's existing propose path, so applied sections stay
//! invisible to recall until a person accepts them.

use std::collections::{BTreeSet, HashSet};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};
use memnoth_engine::{EntityKind, MemoryEngine, now_ms};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The schema string every manifest carries. Unknown schemas are refused by
/// validation rather than half-understood.
pub const PACK_SCHEMA: &str = "mn-pack/1";

const SHA256_HEX_LEN: usize = 64;

/// Lowercase hex SHA-256 of `content` — the canonical form every
/// [`PackSectionRef::content_hash`] is validated against.
pub fn sha256_hex(content: &[u8]) -> String {
    hex::encode(Sha256::digest(content))
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == SHA256_HEX_LEN
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// What kind of source a pack section pins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionKind {
    /// An always-on instruction block.
    Rule,
    /// A reusable skill bundle.
    Skill,
    /// A verified decision or fact reference.
    Decision,
    /// A connection to an external or internal source (repo, doc, ticket).
    Connection,
}

/// One pinned source inside a pack: where it lives (`id`), what it must hash
/// to (`content_hash`), and the scope that governs its disclosure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackSectionRef {
    /// The kind of source this ref pins.
    pub kind: SectionKind,
    /// Source identifier: a rule block id, a skill id, a decision/observation
    /// id, or a connection reference. Non-empty after trimming.
    pub id: String,
    /// Lowercase hex SHA-256 of the pinned content, 64 characters.
    pub content_hash: String,
    /// Team scope governing this section, if narrower than the pack scope.
    /// `None` inherits the pack's team scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    /// Project scope governing this section, if narrower than the pack scope.
    /// `None` inherits the pack's project scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// When this section stops being disclosable (ms since the epoch).
    /// `None` never expires on its own; the pack expiry still applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
}

impl PackSectionRef {
    /// A ref pinned to `content`, hashed here with SHA-256 so a hash typed by
    /// hand can never disagree with the bytes the caller supplied.
    pub fn from_content(kind: SectionKind, id: impl Into<String>, content: &[u8]) -> Self {
        Self {
            kind,
            id: id.into(),
            content_hash: sha256_hex(content),
            team_id: None,
            project_id: None,
            expires_at_ms: None,
        }
    }

    /// A ref to content that was hashed elsewhere (already stored, or hashed
    /// by the owning store). Validation still requires the canonical
    /// lowercase hex form; it cannot re-derive the hash without the bytes.
    pub fn with_hash(
        kind: SectionKind,
        id: impl Into<String>,
        content_hash: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            id: id.into(),
            content_hash: content_hash.into(),
            team_id: None,
            project_id: None,
            expires_at_ms: None,
        }
    }

    /// Narrow this section's disclosure to a team.
    pub fn with_team_id(mut self, team_id: impl Into<String>) -> Self {
        self.team_id = Some(team_id.into());
        self
    }

    /// Narrow this section's disclosure to a project.
    pub fn with_project_id(mut self, project_id: impl Into<String>) -> Self {
        self.project_id = Some(project_id.into());
        self
    }

    /// Stop disclosing this section at `expires_at_ms` (ms since the epoch).
    pub fn with_expires_at_ms(mut self, expires_at_ms: i64) -> Self {
        self.expires_at_ms = Some(expires_at_ms);
        self
    }

    fn validate(&self) -> Result<()> {
        ensure_id(&self.id, "section id")?;
        ensure!(
            is_sha256_hex(&self.content_hash),
            "section {} content_hash must be 64 lowercase hex characters",
            self.id
        );
        if let Some(team_id) = &self.team_id {
            ensure_id(team_id, "section team_id")?;
        }
        if let Some(project_id) = &self.project_id {
            ensure_id(project_id, "section project_id")?;
        }
        if let Some(expires_at_ms) = self.expires_at_ms {
            ensure!(
                expires_at_ms > 0,
                "section {} expires_at_ms must be positive",
                self.id
            );
        }
        Ok(())
    }
}

/// The pack manifest envelope. Unknown fields are refused on read
/// (`deny_unknown_fields`): a manifest this build cannot fully account for
/// is an error, never a partial understanding.
///
/// `owner` is provenance — who published the pack — and is never consulted
/// for authorization. Disclosure reads scope and grants only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextPack {
    /// Manifest schema; must equal [`PACK_SCHEMA`].
    pub schema: String,
    /// Pack name. Non-empty after trimming.
    pub name: String,
    /// Pack version; an immutable revision number, at least 1.
    pub version: u32,
    /// Team this pack is scoped to, if any. At least one of `team_id` /
    /// `project_id` must be present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    /// Project this pack is scoped to, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Owner id (publisher). Display/provenance metadata, not authorization.
    pub owner: String,
    /// When the whole pack stops being disclosable (ms since the epoch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    /// The pinned sections, at least one. [`build_pack`] stores them in
    /// canonical (kind, id) order; validation requires no duplicate
    /// (kind, id) pair regardless of order.
    #[serde(default)]
    pub sections: Vec<PackSectionRef>,
}

impl ContextPack {
    /// Check a manifest — built here or received from elsewhere — before it
    /// is trusted or trimmed. Fails on the first problem found, naming the
    /// field that is wrong.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema == PACK_SCHEMA,
            "pack schema must be {PACK_SCHEMA:?}, got {:?}",
            self.schema
        );
        ensure_id(&self.name, "pack name")?;
        ensure!(self.version >= 1, "pack version must be at least 1");
        ensure_id(&self.owner, "pack owner")?;
        if let Some(team_id) = &self.team_id {
            ensure_id(team_id, "pack team_id")?;
        }
        if let Some(project_id) = &self.project_id {
            ensure_id(project_id, "pack project_id")?;
        }
        ensure!(
            self.team_id.is_some() || self.project_id.is_some(),
            "pack must be scoped to a team, a project, or both"
        );
        if let Some(expires_at_ms) = self.expires_at_ms {
            ensure!(expires_at_ms > 0, "pack expires_at_ms must be positive");
        }
        ensure!(
            !self.sections.is_empty(),
            "pack must contain at least one section"
        );
        let mut seen: HashSet<(SectionKind, &str)> = HashSet::new();
        for section in &self.sections {
            section.validate()?;
            ensure!(
                seen.insert((section.kind, section.id.as_str())),
                "duplicate pack section {}:{}",
                section_kind_name(section.kind),
                section.id
            );
        }
        Ok(())
    }

    /// The packaging manifest's own SHA-256, computed over its canonical
    /// JSON with sections sorted by (kind, id). Two packs with the same
    /// fields and sections hash alike regardless of the order sections were
    /// handed to the builder.
    pub fn manifest_hash(&self) -> String {
        let mut canonical = self.clone();
        sort_sections(&mut canonical.sections);
        let json = serde_json::to_string(&canonical).expect("a pack manifest always serializes");
        sha256_hex(json.as_bytes())
    }
}

fn section_kind_name(kind: SectionKind) -> &'static str {
    match kind {
        SectionKind::Rule => "rule",
        SectionKind::Skill => "skill",
        SectionKind::Decision => "decision",
        SectionKind::Connection => "connection",
    }
}

fn ensure_id(value: &str, what: &str) -> Result<()> {
    ensure!(!value.trim().is_empty(), "{what} must not be empty");
    Ok(())
}

fn sort_sections(sections: &mut [PackSectionRef]) {
    sections.sort_by(|a, b| (a.kind, a.id.as_str()).cmp(&(b.kind, b.id.as_str())));
}

/// Everything about a pack except its sections: one [`build_pack`] call
/// turns a spec plus section refs into a validated [`ContextPack`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackSpec {
    /// Pack name. Non-empty after trimming.
    pub name: String,
    /// Pack version; at least 1.
    pub version: u32,
    /// Team scope, if any. At least one of team/project must be present.
    pub team_id: Option<String>,
    /// Project scope, if any.
    pub project_id: Option<String>,
    /// Owner id (publisher). Provenance only, never authorization.
    pub owner: String,
    /// When the pack stops being disclosable (ms since the epoch).
    pub expires_at_ms: Option<i64>,
}

/// Build a pack from a spec and section refs. Sections are stored in
/// canonical (kind, id) order, then the whole manifest is validated — a
/// malformed hash, an unscoped pack, a duplicate section or an empty
/// section list is an error here, not a manifest someone else must catch.
pub fn build_pack(spec: PackSpec, mut sections: Vec<PackSectionRef>) -> Result<ContextPack> {
    sort_sections(&mut sections);
    let pack = ContextPack {
        schema: PACK_SCHEMA.to_string(),
        name: spec.name,
        version: spec.version,
        team_id: spec.team_id,
        project_id: spec.project_id,
        owner: spec.owner,
        expires_at_ms: spec.expires_at_ms,
        sections,
    };
    pack.validate()?;
    Ok(pack)
}

/// What a viewer may access, as bare id sets. Somebody else's access layer
/// decides membership; this module only intersects the result with pack and
/// section scope.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewerGrants {
    /// Team ids the viewer belongs to may be read as grants.
    #[serde(default)]
    pub team_ids: BTreeSet<String>,
    /// Project ids the viewer may access.
    #[serde(default)]
    pub project_ids: BTreeSet<String>,
}

/// Why a section was withheld by [`trim_pack`]. Checked in this order:
/// `Denied` first (explicit deny beats every allow), then `Expired`, then
/// `NotGranted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// The section id is on the explicit deny list.
    Denied,
    /// The pack or the section is at/past its expiry instant.
    Expired,
    /// The viewer's grants do not cover the pack scope or the section scope.
    NotGranted,
}

/// One withheld section: kind, id and reason. Enough for local accounting
/// (counts by reason); a disclosure surface must render only the aggregate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedSection {
    /// The kind of the withheld source.
    pub kind: SectionKind,
    /// The withheld source id.
    pub id: String,
    /// Why it was withheld.
    pub reason: SkipReason,
}

/// The result of trimming a pack for one viewer: the pack with only the
/// disclosed sections left in it, plus every skipped section and its reason.
/// `offered() == disclosed + skipped` by construction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrimmedPack {
    /// The original manifest (same name, version, scope, owner, expiry)
    /// with `sections` reduced to the disclosed subset, in pack order.
    pub pack: ContextPack,
    /// Every withheld section, in pack order.
    pub skipped: Vec<SkippedSection>,
}

impl TrimmedPack {
    /// Sections considered: disclosed plus skipped.
    pub fn offered(&self) -> usize {
        self.pack.sections.len() + self.skipped.len()
    }

    /// Sections that survived the trim.
    pub fn disclosed(&self) -> usize {
        self.pack.sections.len()
    }
}

fn scope_granted(team_id: Option<&str>, project_id: Option<&str>, grants: &ViewerGrants) -> bool {
    team_id.is_none_or(|team| grants.team_ids.contains(team))
        && project_id.is_none_or(|project| grants.project_ids.contains(project))
}

fn expiry_reached(expires_at_ms: Option<i64>, now_ms: Option<i64>) -> bool {
    matches!((expires_at_ms, now_ms), (Some(exp), Some(now)) if now >= exp)
}

/// Trim a pack before disclosure to one viewer.
///
/// * `denied_section_ids` — explicit denials by section id. A denied section
///   is skipped with [`SkipReason::Denied`] even when the viewer holds every
///   grant; deny is checked before expiry and coverage.
/// * `now_ms` — when given, a pack or section at/past its expiry is skipped
///   with [`SkipReason::Expired`]; when `None`, expiry is not evaluated
///   (an offline preview against cached grants, say).
/// * Otherwise a section is disclosed only when the viewer's grants cover
///   both the pack scope and the section's own scope (either may be absent,
///   in which case it imposes no extra condition); anything else is
///   [`SkipReason::NotGranted`].
///
/// The function is total and pure: it does not validate the pack (call
/// [`ContextPack::validate`] or build through [`build_pack`] first) and it
/// never widens access beyond the grants it was handed.
pub fn trim_pack(
    pack: &ContextPack,
    grants: &ViewerGrants,
    denied_section_ids: &BTreeSet<String>,
    now_ms: Option<i64>,
) -> TrimmedPack {
    let pack_expired = expiry_reached(pack.expires_at_ms, now_ms);
    let pack_granted = scope_granted(pack.team_id.as_deref(), pack.project_id.as_deref(), grants);
    let mut disclosed: Vec<PackSectionRef> = Vec::new();
    let mut skipped: Vec<SkippedSection> = Vec::new();
    for section in &pack.sections {
        let reason = if denied_section_ids.contains(&section.id) {
            Some(SkipReason::Denied)
        } else if pack_expired || expiry_reached(section.expires_at_ms, now_ms) {
            Some(SkipReason::Expired)
        } else if !pack_granted
            || !scope_granted(
                section.team_id.as_deref(),
                section.project_id.as_deref(),
                grants,
            )
        {
            Some(SkipReason::NotGranted)
        } else {
            None
        };
        match reason {
            Some(reason) => skipped.push(SkippedSection {
                kind: section.kind,
                id: section.id.clone(),
                reason,
            }),
            None => disclosed.push(section.clone()),
        }
    }
    TrimmedPack {
        pack: ContextPack {
            sections: disclosed,
            ..pack.clone()
        },
        skipped,
    }
}

/// Bundle-relative path of the canonical manifest in an export.
pub const EXPORT_MANIFEST_PATH: &str = "mn-pack.json";

/// Bundle-relative path of the plain-Markdown host projection in an export.
pub const EXPORT_AGENTS_PATH: &str = "AGENTS.md";

/// Bundle-relative path of the plain-text index in an export.
pub const EXPORT_INDEX_PATH: &str = "PACK-INDEX.txt";

/// One file in a portable pack export: a bundle-relative path and its
/// complete text content. Paths use `/` separators, are never absolute, and
/// name plain files only — a caller writes each file under its chosen
/// export directory without further path handling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportFile {
    /// Path relative to the export bundle root, e.g. `mn-pack.json`.
    pub relative_path: String,
    /// The file's full content. Exports carry references and hashes only,
    /// so content is always text.
    pub content: String,
}

fn single_line(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

fn scope_line(value: Option<&str>) -> String {
    value.map_or_else(|| "none".to_string(), single_line)
}

fn section_line(section: &PackSectionRef) -> String {
    format!(
        "- {} {} sha256:{}",
        section_kind_name(section.kind),
        single_line(&section.id),
        single_line(&section.content_hash)
    )
}

/// The pack an export carries: the original pack's envelope and sections,
/// reduced to the sections the trim disclosed. Matching is by
/// (kind, id, content_hash) against the original pack, so a trimmed pack
/// cannot widen an export beyond the pack it was trimmed from, and the
/// withheld sections (`trimmed.skipped`) are never consulted at all.
fn exported_pack(pack: &ContextPack, trimmed: &TrimmedPack) -> ContextPack {
    let disclosed: BTreeSet<(SectionKind, String, String)> = trimmed
        .pack
        .sections
        .iter()
        .map(|section| {
            (
                section.kind,
                section.id.clone(),
                section.content_hash.clone(),
            )
        })
        .collect();
    let mut sections: Vec<PackSectionRef> = pack
        .sections
        .iter()
        .filter(|section| {
            disclosed.contains(&(
                section.kind,
                section.id.clone(),
                section.content_hash.clone(),
            ))
        })
        .cloned()
        .collect();
    sort_sections(&mut sections);
    ContextPack {
        sections,
        ..pack.clone()
    }
}

fn render_manifest_json(exported: &ContextPack) -> String {
    // Sections are already in canonical order, so this is the same compact
    // serialization `ContextPack::manifest_hash` digests, newline-terminated.
    let json = serde_json::to_string(exported).expect("a pack manifest always serializes");
    format!("{json}\n")
}

fn render_agents_md(exported: &ContextPack) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "# Context pack: {}\n\n",
        single_line(&exported.name)
    ));
    out.push_str(&format!("- Schema: {}\n", single_line(&exported.schema)));
    out.push_str(&format!("- Version: {}\n", exported.version));
    out.push_str(&format!(
        "- Team: {}\n",
        scope_line(exported.team_id.as_deref())
    ));
    out.push_str(&format!(
        "- Project: {}\n",
        scope_line(exported.project_id.as_deref())
    ));
    out.push_str(&format!("- Owner: {}\n", single_line(&exported.owner)));
    if let Some(expires_at_ms) = exported.expires_at_ms {
        out.push_str(&format!("- Expires (ms since epoch): {expires_at_ms}\n"));
    }
    out.push_str(&format!(
        "- Manifest SHA-256: {}\n",
        exported.manifest_hash()
    ));
    out.push_str(
        "\nSections are references only; resolve each by id and verify its SHA-256 before use.\n\n## Sections\n\n",
    );
    if exported.sections.is_empty() {
        out.push_str("- none\n");
    } else {
        for section in &exported.sections {
            out.push_str(&section_line(section));
            out.push('\n');
        }
    }
    out
}

fn render_index_txt(original: &ContextPack, exported: &ContextPack) -> String {
    let offered = original.sections.len();
    let disclosed = exported.sections.len();
    let mut out = String::new();
    out.push_str(&format!("{} export index\n", single_line(&exported.schema)));
    out.push_str(&format!("pack: {}\n", single_line(&exported.name)));
    out.push_str(&format!("version: {}\n", exported.version));
    out.push_str(&format!("schema: {}\n", single_line(&exported.schema)));
    out.push_str(&format!("manifest_file: {EXPORT_MANIFEST_PATH}\n"));
    out.push_str(&format!("manifest_sha256: {}\n", exported.manifest_hash()));
    out.push_str(&format!("agents_file: {EXPORT_AGENTS_PATH}\n"));
    out.push_str(&format!("offered: {offered}\n"));
    out.push_str(&format!("disclosed: {disclosed}\n"));
    // Counts only: withheld sections contribute arithmetic, never ids,
    // hashes or scopes, so the index cannot enumerate what was withheld.
    out.push_str(&format!("withheld: {}\n", offered - disclosed));
    out.push_str("files:\n");
    for path in [EXPORT_MANIFEST_PATH, EXPORT_AGENTS_PATH, EXPORT_INDEX_PATH] {
        out.push_str(&format!("- {path}\n"));
    }
    out.push_str("sections:\n");
    if exported.sections.is_empty() {
        out.push_str("- none\n");
    } else {
        for section in &exported.sections {
            out.push_str(&section_line(section));
            out.push('\n');
        }
    }
    out
}

/// Project a trimmed pack into its portable export files.
///
/// Pure and deterministic: no I/O, no timestamps, no randomness — the same
/// inputs always produce the same files in the same order:
///
/// 1. [`EXPORT_MANIFEST_PATH`] — the canonical `mn-pack/1` manifest JSON of
///    the exported pack (compact, sections sorted by (kind, id),
///    newline-terminated). Parsing it back yields the exported pack with
///    the same [`ContextPack::manifest_hash`]; when the trim disclosed
///    every section, that hash is the original pack's hash.
/// 2. [`EXPORT_AGENTS_PATH`] — the single generic host projection: a
///    Markdown rendering with the pack title, scope and a sections list of
///    ids and SHA-256 hashes. It carries references only, never bodies,
///    and invents no host-specific configuration shape.
/// 3. [`EXPORT_INDEX_PATH`] — a plain-text index naming the bundle files
///    and the offered/disclosed/withheld counts.
///
/// Only disclosed sections appear, in any file: the exported sections are
/// the intersection of `trimmed.pack.sections` with `pack.sections` by
/// (kind, id, content_hash), taken from `pack` and canonically sorted, so
/// a section the trim does not disclose — or one that is not in the pack
/// at all — can never reach an export. Withheld sections contribute only
/// the withheld *count* in the index; their ids, hashes and scopes are
/// never read or rendered here.
///
/// `trimmed` is expected to come from [`trim_pack`] on `pack`; like
/// `trim_pack`, this function does not validate its inputs. A trim that
/// disclosed nothing projects to an empty section list in every file
/// (such a manifest does not pass [`ContextPack::validate`] until a
/// section is disclosed) rather than inventing content.
pub fn export_pack(pack: &ContextPack, trimmed: &TrimmedPack) -> Vec<ExportFile> {
    let exported = exported_pack(pack, trimmed);
    vec![
        ExportFile {
            relative_path: EXPORT_MANIFEST_PATH.to_string(),
            content: render_manifest_json(&exported),
        },
        ExportFile {
            relative_path: EXPORT_AGENTS_PATH.to_string(),
            content: render_agents_md(&exported),
        },
        ExportFile {
            relative_path: EXPORT_INDEX_PATH.to_string(),
            content: render_index_txt(pack, &exported),
        },
    ]
}

/// Load a pack manifest from an export directory written by [`export_pack`].
///
/// Reads `<dir>/`[`EXPORT_MANIFEST_PATH`] and verifies the manifest itself:
///
/// * the file must be readable and parse as a [`ContextPack`];
/// * [`ContextPack::validate`] must pass — schema, scope, sections and
///   every section's content-hash form are checked, so an unknown schema
///   or a malformed section hash is refused, never half-understood;
/// * the file bytes must be the canonical export serialization (compact
///   JSON, sections sorted by (kind, id), trailing newline optional): the
///   SHA-256 of the file content (sans trailing line ending) must equal
///   [`ContextPack::manifest_hash`], i.e. the hash of the canonical
///   re-serialization of the parsed pack. Non-canonical bytes — a
///   reordered section list, pretty-printing, hand-edited formatting —
///   are a manifest hash mismatch, not an equivalent pack;
/// * when `<dir>/`[`EXPORT_INDEX_PATH`] is also present, its recorded
///   `manifest_sha256:` must equal the same manifest hash, so a manifest
///   edited after export (or an edited index) is a hash mismatch. A
///   directory carrying only the manifest still loads.
///
/// Errors name the failing stage so a caller can tell a missing file, a
/// malformed JSON document, an invalid/unknown-schema manifest and a hash
/// mismatch apart without matching on the underlying cause.
///
/// Section *bodies* are not fetched or checked here: exports carry
/// references and hashes only, so a loaded section ref records the hash
/// its body must match when a later slice resolves it from the store that
/// owns it. An export whose trim disclosed nothing (empty section list)
/// does not pass validation and is refused here, as [`export_pack`]
/// documents.
pub fn load_pack(dir: &Path) -> Result<ContextPack> {
    let manifest_path = dir.join(EXPORT_MANIFEST_PATH);
    let raw = std::fs::read_to_string(&manifest_path)
        .with_context(|| format!("cannot read pack manifest {}", manifest_path.display()))?;
    let pack: ContextPack = serde_json::from_str(&raw).with_context(|| {
        format!(
            "malformed pack manifest JSON in {}",
            manifest_path.display()
        )
    })?;
    pack.validate()
        .with_context(|| format!("invalid pack manifest in {}", manifest_path.display()))?;

    let file_json = raw.trim_end_matches(['\r', '\n']);
    let file_hash = sha256_hex(file_json.as_bytes());
    let manifest_hash = pack.manifest_hash();
    ensure!(
        file_hash == manifest_hash,
        "pack manifest hash mismatch in {}: file content hashes to {file_hash} \
         but the canonical manifest hash is {manifest_hash}",
        manifest_path.display()
    );

    verify_index_manifest_hash(dir, &manifest_hash)?;
    Ok(pack)
}

/// Cross-check the exported index's recorded manifest hash, when an index
/// is present beside the manifest. Absence of the index is not an error:
/// the manifest's own canonical-hash check already ran. A present index
/// that records no well-formed `manifest_sha256:` — or a different one —
/// is a hash mismatch, never silently skipped.
fn verify_index_manifest_hash(dir: &Path, manifest_hash: &str) -> Result<()> {
    let index_path = dir.join(EXPORT_INDEX_PATH);
    if !index_path.is_file() {
        return Ok(());
    }
    let index = std::fs::read_to_string(&index_path)
        .with_context(|| format!("cannot read pack index {}", index_path.display()))?;
    let recorded = index
        .lines()
        .find_map(|line| line.trim().strip_prefix("manifest_sha256:"))
        .map(str::trim);
    let recorded = recorded.ok_or_else(|| {
        anyhow::anyhow!(
            "pack manifest hash mismatch: {} records no manifest_sha256",
            index_path.display()
        )
    })?;
    ensure!(
        is_sha256_hex(recorded),
        "pack manifest hash mismatch: {} records a malformed manifest_sha256 {recorded:?}",
        index_path.display()
    );
    ensure!(
        recorded == manifest_hash,
        "pack manifest hash mismatch: {} records manifest_sha256 {recorded} \
         but {} hashes to {manifest_hash}",
        index_path.display(),
        dir.join(EXPORT_MANIFEST_PATH).display()
    );
    Ok(())
}

/// Load an exported pack and trim it for one viewer in a single step:
/// [`load_pack`] followed by [`trim_pack`].
///
/// All of [`load_pack`]'s verification and all of [`trim_pack`]'s
/// semantics apply unchanged — deny wins over allow, expiry is evaluated
/// only when `now_ms` is given, and grants must cover both pack and
/// section scope. The trimmed result is a disclosure result, not a
/// loadable manifest, so it is not re-validated: disclosing nothing is an
/// `Ok` trim with every section in `skipped`, not an error.
pub fn load_pack_trimmed(
    dir: &Path,
    grants: &ViewerGrants,
    denied_section_ids: &BTreeSet<String>,
    now_ms: Option<i64>,
) -> Result<TrimmedPack> {
    let pack = load_pack(dir)?;
    Ok(trim_pack(&pack, grants, denied_section_ids, now_ms))
}

/// The outcome of [`write_export`], in planned-file order within each list.
/// `written + unchanged + conflicts` accounts for every planned file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteReport {
    /// Files created or written by this call.
    pub written: Vec<String>,
    /// Files already present with byte-identical content; left untouched.
    pub unchanged: Vec<String>,
    /// Files whose existing content differs from the planned content (or
    /// that cannot be a plain file at the planned path). Non-empty means
    /// the write was refused as a whole: see [`write_export`].
    pub conflicts: Vec<String>,
}

impl WriteReport {
    /// Whether the write was refused: at least one planned file conflicted
    /// with what is already on disk, so nothing was written.
    pub fn has_conflicts(&self) -> bool {
        !self.conflicts.is_empty()
    }
}

/// One planned write: an export file and the confined target path it maps
/// to under the export directory.
struct PlannedWrite<'a> {
    file: &'a ExportFile,
    target: PathBuf,
}

/// Normalize an export-relative path, refusing anything that is not a
/// plain relative file path confined under the export directory:
/// absolute paths (POSIX or Windows drive/UNC forms), `..` components,
/// empty components and paths naming no file are all errors. Both `/`
/// and `\` separate components, on every platform, because export paths
/// are written with `/` but must still be confined when read on Windows.
fn confined_relative_path(relative_path: &str) -> Result<PathBuf> {
    ensure!(
        !relative_path.is_empty(),
        "export file path must not be empty"
    );
    ensure!(
        !relative_path.contains('\0'),
        "export file path {relative_path:?} contains a NUL byte"
    );
    ensure!(
        !relative_path.starts_with(['/', '\\']),
        "export file path {relative_path:?} is absolute and escapes the export directory"
    );
    let bytes = relative_path.as_bytes();
    ensure!(
        bytes.len() < 2 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic(),
        "export file path {relative_path:?} is absolute and escapes the export directory"
    );
    ensure!(
        !Path::new(relative_path).components().any(|component| {
            matches!(
                component,
                Component::RootDir | Component::Prefix(_) | Component::ParentDir
            )
        }),
        "export file path {relative_path:?} escapes the export directory"
    );
    let mut normalized = PathBuf::new();
    for raw in relative_path.split(['/', '\\']) {
        ensure!(
            !raw.is_empty(),
            "export file path {relative_path:?} has an empty path component"
        );
        ensure!(
            raw != "..",
            "export file path {relative_path:?} escapes the export directory"
        );
        if raw != "." {
            normalized.push(raw);
        }
    }
    ensure!(
        !normalized.as_os_str().is_empty() && normalized.is_relative(),
        "export file path {relative_path:?} names no file inside the export directory"
    );
    Ok(normalized)
}

/// Refuse a planned target whose nearest existing ancestor resolves
/// outside the export directory (a pre-planted link inside the export
/// directory must not smuggle a write out of it). Checked for every
/// planned write before anything is written.
fn ensure_existing_ancestor_inside(canonical_dir: &Path, target: &Path) -> Result<()> {
    let mut ancestor = target.parent();
    while let Some(path) = ancestor {
        if path.exists() {
            let canonical = std::fs::canonicalize(path).with_context(|| {
                format!(
                    "cannot resolve export file {} inside {}",
                    target.display(),
                    canonical_dir.display()
                )
            })?;
            ensure!(
                canonical.starts_with(canonical_dir),
                "export file {} escapes the export directory through {}",
                target.display(),
                path.display()
            );
            return Ok(());
        }
        ancestor = path.parent();
    }
    Ok(())
}

/// Publish an exported file set into `dir`.
///
/// Publishing is all-or-nothing over the planned writes, mirroring the
/// immutable-revision rule: a published byte is never silently edited,
/// and a directory is never left holding half of one revision and half
/// of another. Concretely, in order:
///
/// 1. **Validate every path first.** Each [`ExportFile::relative_path`]
///    must normalize to a plain relative file path confined under `dir`
///    (no absolute paths, no `..` escapes — see
///    `confined_relative_path`) and no two files may plan the same
///    normalized path. A bad or duplicate path is an `Err` before
///    anything is created or written.
/// 2. **Inspect every target.** A target that already exists with
///    byte-identical content is `unchanged` and is left untouched; a
///    target that exists with different content — or exists but is not
///    a readable plain file — is a conflict. If any conflict exists,
///    nothing is written at all: no planned file is created, modified
///    or deleted, and `dir` is not created either. The returned
///    [`WriteReport`] carries the conflict list (`written` is empty,
///    `has_conflicts()` is true) so a caller can name exactly which
///    files block the publish. Re-running the same export over its own
///    identical output is therefore a clean `unchanged` success, while
///    publishing a different revision over an existing export is
///    refused whole — the caller picks a fresh directory (or removes
///    the old export) rather than mixing revisions in place.
/// 3. **Create `dir`** with `create_dir_all`, and confirm no planned
///    write escapes through a pre-existing ancestor inside `dir`
///    (see `ensure_existing_ancestor_inside`).
/// 4. **Write** each remaining file, creating parent directories as
///    needed, and report it `written`.
///
/// The all-or-nothing guarantee covers validation: escapes, duplicates
/// and conflicts are all decided before the first write. An I/O failure
/// mid-write (disk full, permissions changed underfoot) is an `Err`
/// and can leave earlier planned files written; this function does not
/// roll those back.
pub fn write_export(dir: &Path, exported_files: &[ExportFile]) -> Result<WriteReport> {
    // Phase 1: path validation and duplicate detection, before any I/O.
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut planned: Vec<PlannedWrite<'_>> = Vec::with_capacity(exported_files.len());
    for file in exported_files {
        let normalized = confined_relative_path(&file.relative_path)?;
        ensure!(
            seen.insert(normalized.clone()),
            "duplicate export file path {:?}",
            file.relative_path
        );
        planned.push(PlannedWrite {
            file,
            target: dir.join(normalized),
        });
    }

    // Phase 2: inspect every existing target; decide conflicts up front.
    let mut unchanged: Vec<String> = Vec::new();
    let mut conflicts: Vec<String> = Vec::new();
    let mut to_write: Vec<usize> = Vec::new();
    for (index, plan) in planned.iter().enumerate() {
        match std::fs::symlink_metadata(&plan.target) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                to_write.push(index);
            }
            Err(err) => {
                return Err(err).with_context(|| {
                    format!("cannot inspect export file {}", plan.target.display())
                });
            }
            Ok(metadata) if metadata.is_dir() => {
                conflicts.push(plan.file.relative_path.clone());
            }
            Ok(_) => match std::fs::read(&plan.target) {
                Ok(existing) if existing == plan.file.content.as_bytes() => {
                    unchanged.push(plan.file.relative_path.clone());
                }
                Ok(_) => {
                    conflicts.push(plan.file.relative_path.clone());
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    // The entry exists but is not a readable file (a
                    // dangling link, say): it cannot be published over.
                    conflicts.push(plan.file.relative_path.clone());
                }
                Err(err) => {
                    return Err(err).with_context(|| {
                        format!("cannot read existing export file {}", plan.target.display())
                    });
                }
            },
        }
    }
    if !conflicts.is_empty() {
        return Ok(WriteReport {
            written: Vec::new(),
            unchanged,
            conflicts,
        });
    }

    // Phase 3: create the directory, then confirm confinement on disk.
    std::fs::create_dir_all(dir)
        .with_context(|| format!("cannot create export directory {}", dir.display()))?;
    let canonical_dir = std::fs::canonicalize(dir)
        .with_context(|| format!("cannot resolve export directory {}", dir.display()))?;
    for &index in &to_write {
        ensure_existing_ancestor_inside(&canonical_dir, &planned[index].target)?;
    }

    // Phase 4: write the surviving planned files.
    let mut written: Vec<String> = Vec::new();
    for index in to_write {
        let plan = &planned[index];
        if let Some(parent) = plan.target.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create export directory {}", parent.display()))?;
        }
        std::fs::write(&plan.target, plan.file.content.as_bytes())
            .with_context(|| format!("cannot write export file {}", plan.target.display()))?;
        written.push(plan.file.relative_path.clone());
    }
    Ok(WriteReport {
        written,
        unchanged,
        conflicts: Vec::new(),
    })
}

/// Verify a written export directory end to end and return its pack.
///
/// [`load_pack`] runs first — canonical manifest bytes, manifest
/// validation, and the index's recorded `manifest_sha256:` when
/// `PACK-INDEX.txt` is present. On top of that, when `AGENTS.md` is
/// present its recorded `- Manifest SHA-256:` must equal the same
/// recomputed [`ContextPack::manifest_hash`]; a present `AGENTS.md`
/// recording no well-formed hash, or a different one, is a hash
/// mismatch, never silently skipped. An absent `AGENTS.md` makes that
/// one check inapplicable (a manifest-only directory still verifies,
/// exactly as it still loads).
///
/// A directory written by [`write_export`] from [`export_pack`] output
/// verifies by construction; this is the check that catches a later
/// edit to any of the three files.
pub fn verify_export_dir(dir: &Path) -> Result<ContextPack> {
    let pack = load_pack(dir)?;
    verify_agents_manifest_hash(dir, &pack.manifest_hash())?;
    Ok(pack)
}

/// Cross-check the agents projection's recorded manifest hash, when the
/// file is present beside the manifest. Absence is not an error (see
/// [`verify_export_dir`]); a present file recording no well-formed
/// `- Manifest SHA-256:` — or a different one — is a hash mismatch.
fn verify_agents_manifest_hash(dir: &Path, manifest_hash: &str) -> Result<()> {
    let agents_path = dir.join(EXPORT_AGENTS_PATH);
    match std::fs::symlink_metadata(&agents_path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(err).with_context(|| {
                format!("cannot inspect pack agents file {}", agents_path.display())
            });
        }
        Ok(_) => {}
    }
    let agents = std::fs::read_to_string(&agents_path)
        .with_context(|| format!("cannot read pack agents file {}", agents_path.display()))?;
    let recorded = agents
        .lines()
        .find_map(|line| line.trim().strip_prefix("- Manifest SHA-256:"))
        .map(str::trim);
    let recorded = recorded.ok_or_else(|| {
        anyhow::anyhow!(
            "pack manifest hash mismatch: {} records no Manifest SHA-256",
            agents_path.display()
        )
    })?;
    ensure!(
        is_sha256_hex(recorded),
        "pack manifest hash mismatch: {} records a malformed Manifest SHA-256 {recorded:?}",
        agents_path.display()
    );
    ensure!(
        recorded == manifest_hash,
        "pack manifest hash mismatch: {} records Manifest SHA-256 {recorded} \
         but {} hashes to {manifest_hash}",
        agents_path.display(),
        dir.join(EXPORT_MANIFEST_PATH).display()
    );
    Ok(())
}

/// Why a disclosed section was not planned by [`plan_apply`]. Checks run in
/// this order: a malformed pinned hash is refused before any body is fetched,
/// then a missing body, then a hash mismatch, then non-UTF-8 content, then
/// empty content — so the reason names the first check that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplySkipReason {
    /// The callback returned no body for this section, so there is nothing
    /// whose hash could be verified.
    BodyMissing,
    /// The section's `content_hash` is not canonical lowercase SHA-256 hex,
    /// so no fetched body could ever be verified against it.
    HashMissing,
    /// The fetched body's SHA-256 does not equal the pinned `content_hash`.
    HashMismatch,
    /// The fetched body hashes correctly but is not valid UTF-8. Refused
    /// rather than lossily converted: a lossy rendering is not the pinned
    /// content, and proposing it would record text nobody verified.
    NonUtf8,
    /// The verified body is empty or whitespace only; the proposal path
    /// cannot record an empty belief.
    EmptyContent,
}

/// One disclosed section withheld from an apply plan: kind, id and reason.
/// Bodies of skipped sections are never proposed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplySkippedSection {
    /// The kind of the withheld source.
    pub kind: SectionKind,
    /// The withheld source id.
    pub id: String,
    /// Why it was withheld.
    pub reason: ApplySkipReason,
}

/// One verified section body, ready to propose. `content_hash` is the
/// pinned hash the body was verified against (equal to
/// [`sha256_hex`] of the fetched bytes by construction).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyItem {
    /// The kind of the source this body came from.
    pub kind: SectionKind,
    /// The source id.
    pub id: String,
    /// The verified body as text (UTF-8 checked; never lossily converted).
    pub content: String,
    /// The pinned content hash the body verified against.
    pub content_hash: String,
}

/// The result of [`plan_apply`]: the verified bodies to apply, beside every
/// disclosed section that was skipped with a reason. Planning is the dry
/// run — it writes nothing; a caller that does not apply simply reports or
/// renders this plan and never calls [`apply_pack`].
///
/// Accounting: [`offered`](ApplyPlan::offered) counts the disclosed sections
/// handed to [`plan_apply`], and `offered == items.len() + skipped.len()`
/// always. Sections already withheld by the trim are counted separately in
/// `trim_skipped`; they are not fetched, not planned, and not part of this
/// accounting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyPlan {
    /// Pack name from the trimmed pack, carried into proposal provenance.
    pub pack_name: String,
    /// Pack version from the trimmed pack.
    pub pack_version: u32,
    /// Manifest hash of the trimmed pack (its disclosed sections only).
    pub pack_manifest_hash: String,
    /// Verified bodies, in disclosed-section order.
    pub items: Vec<ApplyItem>,
    /// Disclosed sections that could not be verified, with reasons.
    pub skipped: Vec<ApplySkippedSection>,
    /// Sections withheld by the trim before planning; reported for
    /// completeness, never fetched or applied.
    pub trim_skipped: usize,
}

impl ApplyPlan {
    /// Disclosed sections considered by the plan: planned plus skipped.
    pub fn offered(&self) -> usize {
        self.items.len() + self.skipped.len()
    }
}

/// Plan an apply for a trimmed pack without writing anything.
///
/// For each disclosed section (`trimmed.pack.sections`, in order) the body
/// is fetched through `bodies` — the caller owns the store that holds the
/// bodies, so this module stays I/O-free — and checked, in order:
///
/// 1. the pinned `content_hash` must be canonical lowercase SHA-256 hex,
///    otherwise the section is skipped [`ApplySkipReason::HashMissing`]
///    and no body is fetched for it;
/// 2. `bodies` must return bytes, otherwise
///    [`ApplySkipReason::BodyMissing`];
/// 3. `sha256(body)` must equal the pinned hash, otherwise
///    [`ApplySkipReason::HashMismatch`] — a mismatched body is never
///    applied, whatever it contains;
/// 4. the verified bytes must be valid UTF-8, otherwise
///    [`ApplySkipReason::NonUtf8`] (refused, never lossily converted);
/// 5. the text must be non-empty after trimming, otherwise
///    [`ApplySkipReason::EmptyContent`].
///
/// A section passing every check becomes an [`ApplyItem`]. Sections the
/// trim already withheld (`trimmed.skipped`) are never passed to `bodies`
/// and never planned; only their count is carried into the plan.
///
/// This is the dry run: rendering or reporting the plan applies nothing.
/// A caller with apply disabled (`apply == false`) stops here; only a
/// caller that applies calls [`apply_pack`] with the plan.
///
/// Like [`trim_pack`], this function does not validate the pack; build
/// through [`build_pack`] or load through [`load_pack`] first.
pub fn plan_apply(
    trimmed: &TrimmedPack,
    bodies: &dyn Fn(&PackSectionRef) -> Option<Vec<u8>>,
) -> ApplyPlan {
    let mut items: Vec<ApplyItem> = Vec::new();
    let mut skipped: Vec<ApplySkippedSection> = Vec::new();
    for section in &trimmed.pack.sections {
        let reason = if !is_sha256_hex(&section.content_hash) {
            Some(ApplySkipReason::HashMissing)
        } else if let Some(body) = bodies(section) {
            if sha256_hex(&body) != section.content_hash {
                Some(ApplySkipReason::HashMismatch)
            } else {
                match String::from_utf8(body) {
                    Err(_) => Some(ApplySkipReason::NonUtf8),
                    Ok(content) if content.trim().is_empty() => Some(ApplySkipReason::EmptyContent),
                    Ok(content) => {
                        items.push(ApplyItem {
                            kind: section.kind,
                            id: section.id.clone(),
                            content,
                            content_hash: section.content_hash.clone(),
                        });
                        None
                    }
                }
            }
        } else {
            Some(ApplySkipReason::BodyMissing)
        };
        if let Some(reason) = reason {
            skipped.push(ApplySkippedSection {
                kind: section.kind,
                id: section.id.clone(),
                reason,
            });
        }
    }
    ApplyPlan {
        pack_name: trimmed.pack.name.clone(),
        pack_version: trimmed.pack.version,
        pack_manifest_hash: trimmed.pack.manifest_hash(),
        items,
        skipped,
        trim_skipped: trimmed.skipped.len(),
    }
}

/// The entity an applied pack section is proposed about: one bucket per
/// pack, following the external-import bucket pattern — a fixed generic
/// prefix plus the pack name with whitespace run to `-`, capped so a long
/// name cannot mint an unbounded entity. The pack name is identity here,
/// never an inference about structure the pack does not have.
fn apply_entity_name(pack_name: &str) -> String {
    let bucket: String = pack_name
        .chars()
        .map(|ch| if ch.is_whitespace() { '-' } else { ch })
        .take(80)
        .collect();
    let bucket = bucket.trim_matches('-');
    if bucket.is_empty() {
        "pack:unnamed".to_string()
    } else {
        format!("pack:{bucket}")
    }
}

/// The vault observation kind a proposed section is recorded under.
/// Acceptance carries this kind into the observation, and the vault only
/// reads the kinds it knows, so a section kind the vault has no word for
/// is proposed as a fact and keeps its real kind in the provenance;
/// decisions keep their own kind.
fn apply_observation_kind(kind: SectionKind) -> &'static str {
    match kind {
        SectionKind::Decision => "decision",
        SectionKind::Rule | SectionKind::Skill | SectionKind::Connection => "fact",
    }
}

/// Provenance for one applied proposal: who proposed it, and the pack and
/// section identity it came from, so acceptance keeps the full lineage.
fn apply_provenance(plan: &ApplyPlan, item: &ApplyItem) -> serde_json::Value {
    serde_json::json!({
        "user": crate::vault::acting_user(None),
        "agent": "cli",
        "source_kind": "context-pack",
        "pack_name": plan.pack_name,
        "pack_version": plan.pack_version,
        "pack_manifest_hash": plan.pack_manifest_hash,
        "section_kind": section_kind_name(item.kind),
        "section_id": item.id,
        "content_hash": item.content_hash,
    })
}

/// One proposal an apply created or joined, in plan order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedProposal {
    /// The kind of the source that was proposed.
    pub kind: SectionKind,
    /// The source id that was proposed.
    pub id: String,
    /// The proposal row id in the engine.
    pub proposal_id: i64,
    /// `true` when this call created the proposal; `false` when an
    /// identical proposal was already waiting and this call joined it
    /// (the engine's dedupe — re-applying a plan creates no duplicates).
    pub created: bool,
}

/// The outcome of [`apply_pack`]: one [`AppliedProposal`] per planned item,
/// beside the plan's skipped sections for a complete receipt.
/// `offered == created + joined + skipped` always.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyReport {
    /// Pack name from the plan.
    pub pack_name: String,
    /// Pack version from the plan.
    pub pack_version: u32,
    /// Manifest hash of the trimmed pack the plan was made from.
    pub pack_manifest_hash: String,
    /// Proposals created or joined, in plan order.
    pub proposals: Vec<AppliedProposal>,
    /// Disclosed sections the plan skipped; never proposed.
    pub skipped: Vec<ApplySkippedSection>,
}

impl ApplyReport {
    /// Disclosed sections considered: proposed (created or joined) plus
    /// skipped.
    pub fn offered(&self) -> usize {
        self.proposals.len() + self.skipped.len()
    }

    /// Proposals newly created by this apply.
    pub fn created_count(&self) -> usize {
        self.proposals.iter().filter(|p| p.created).count()
    }

    /// Proposals that were already waiting and were joined, not duplicated.
    pub fn joined_count(&self) -> usize {
        self.proposals.len() - self.created_count()
    }

    /// Ids of proposals this apply created, in plan order.
    pub fn created_ids(&self) -> Vec<i64> {
        self.proposals
            .iter()
            .filter(|p| p.created)
            .map(|p| p.proposal_id)
            .collect()
    }

    /// Ids of already-waiting proposals this apply joined, in plan order.
    pub fn joined_ids(&self) -> Vec<i64> {
        self.proposals
            .iter()
            .filter(|p| !p.created)
            .map(|p| p.proposal_id)
            .collect()
    }
}

/// Apply a plan: propose each planned body through the engine's existing
/// propose path — the same call `vault propose` and the external importer
/// make ([`MemoryEngine::propose_belief_with`]), with richer provenance.
///
/// Each item is proposed about the entity [`apply_entity_name`] derives
/// from the pack name (`pack:<pack name>`), as a `fact` (a `decision`
/// section keeps the `decision` kind), at confidence 0.9, with provenance
/// naming the pack, its manifest hash and the section. Proposals are not
/// beliefs: they land in the proposals table, so recall and search cannot
/// see them until a person accepts one.
///
/// Idempotent: the engine dedupes an identical still-open proposal for the
/// same entity, so re-applying the same plan joins the waiting proposals
/// (`created == false`) instead of duplicating them.
///
/// Returns `Err` on the first engine failure, naming the section; items
/// already proposed by this call stay proposed (each propose is its own
/// insert, as in the external importer). An item with empty content —
/// impossible from [`plan_apply`], possible in a hand-built plan — is
/// refused before anything is proposed.
pub fn apply_pack(engine: &MemoryEngine, plan: &ApplyPlan) -> Result<ApplyReport> {
    for item in &plan.items {
        ensure!(
            !item.content.trim().is_empty(),
            "pack section {}:{} has empty content and cannot be proposed",
            section_kind_name(item.kind),
            item.id
        );
    }
    let entity_name = apply_entity_name(&plan.pack_name);
    let now = now_ms();
    let mut proposals: Vec<AppliedProposal> = Vec::with_capacity(plan.items.len());
    for item in &plan.items {
        let (proposal_id, created) = engine
            .propose_belief_with(
                &entity_name,
                EntityKind::Other,
                item.content.trim(),
                apply_observation_kind(item.kind),
                0.9,
                &apply_provenance(plan, item).to_string(),
                now,
                None,
                None,
            )
            .with_context(|| {
                format!(
                    "cannot propose pack section {}:{}",
                    section_kind_name(item.kind),
                    item.id
                )
            })?;
        proposals.push(AppliedProposal {
            kind: item.kind,
            id: item.id.clone(),
            proposal_id,
            created,
        });
    }
    Ok(ApplyReport {
        pack_name: plan.pack_name.clone(),
        pack_version: plan.pack_version,
        pack_manifest_hash: plan.pack_manifest_hash.clone(),
        proposals,
        skipped: plan.skipped.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> PackSpec {
        PackSpec {
            name: "backend cohort".to_string(),
            version: 3,
            team_id: Some("team-payments".to_string()),
            project_id: Some("proj-payments".to_string()),
            owner: "owner-1".to_string(),
            expires_at_ms: None,
        }
    }

    fn sample_pack() -> ContextPack {
        build_pack(
            spec(),
            vec![
                PackSectionRef::from_content(SectionKind::Rule, "rule-base", b"always run tests"),
                PackSectionRef::from_content(SectionKind::Skill, "skill-triage", b"skill body")
                    .with_project_id("proj-payments"),
                PackSectionRef::from_content(SectionKind::Decision, "decision-118", b"ship weekly")
                    .with_team_id("team-payments")
                    .with_project_id("proj-payments"),
                PackSectionRef::from_content(SectionKind::Connection, "repo-api", b"repo pointer")
                    .with_project_id("proj-other"),
            ],
        )
        .expect("sample pack builds")
    }

    fn grants(teams: &[&str], projects: &[&str]) -> ViewerGrants {
        ViewerGrants {
            team_ids: teams.iter().map(|s| s.to_string()).collect(),
            project_ids: projects.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn denied(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    fn disclosed_ids(trimmed: &TrimmedPack) -> Vec<&str> {
        trimmed
            .pack
            .sections
            .iter()
            .map(|s| s.id.as_str())
            .collect()
    }

    fn skipped_pairs(trimmed: &TrimmedPack) -> Vec<(&str, SkipReason)> {
        trimmed
            .skipped
            .iter()
            .map(|s| (s.id.as_str(), s.reason))
            .collect()
    }

    fn export_file<'a>(files: &'a [ExportFile], path: &str) -> &'a ExportFile {
        files
            .iter()
            .find(|file| file.relative_path == path)
            .unwrap_or_else(|| panic!("export has no {path} file"))
    }

    fn section_by_id<'a>(pack: &'a ContextPack, id: &str) -> &'a PackSectionRef {
        pack.sections
            .iter()
            .find(|section| section.id == id)
            .unwrap_or_else(|| panic!("pack has no section {id}"))
    }

    #[test]
    fn round_trip_preserves_manifest() {
        let pack = sample_pack();
        let json = serde_json::to_string(&pack).expect("pack serializes");
        let restored: ContextPack = serde_json::from_str(&json).expect("pack parses");
        assert_eq!(restored, pack);
        assert_eq!(restored.manifest_hash(), pack.manifest_hash());
        restored.validate().expect("restored pack validates");
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let pack = sample_pack();
        let mut value = serde_json::to_value(&pack).expect("pack converts");
        value
            .as_object_mut()
            .expect("manifest is an object")
            .insert("surprise".to_string(), serde_json::json!(true));
        let parsed: Result<ContextPack, _> = serde_json::from_value(value);
        assert!(parsed.is_err(), "unknown manifest field must be refused");
    }

    #[test]
    fn build_pack_rejects_unscoped_empty_and_version_zero() {
        let section = vec![PackSectionRef::from_content(SectionKind::Rule, "r", b"x")];
        let mut unscoped = spec();
        unscoped.team_id = None;
        unscoped.project_id = None;
        assert!(build_pack(unscoped, section.clone()).is_err());

        assert!(
            build_pack(spec(), Vec::new()).is_err(),
            "empty pack refused"
        );

        let mut version_zero = spec();
        version_zero.version = 0;
        assert!(build_pack(version_zero, section).is_err());
    }

    #[test]
    fn build_pack_rejects_duplicates_and_bad_hashes() {
        let duplicate = vec![
            PackSectionRef::from_content(SectionKind::Skill, "s", b"one"),
            PackSectionRef::from_content(SectionKind::Skill, "s", b"two"),
        ];
        assert!(
            build_pack(spec(), duplicate).is_err(),
            "duplicate (kind, id) refused"
        );

        // The same id under a different kind is a different section.
        let distinct_kinds = vec![
            PackSectionRef::from_content(SectionKind::Skill, "s", b"one"),
            PackSectionRef::from_content(SectionKind::Rule, "s", b"two"),
        ];
        assert!(build_pack(spec(), distinct_kinds).is_ok());

        let bad_hash = vec![PackSectionRef::with_hash(
            SectionKind::Skill,
            "s",
            "not-a-hash",
        )];
        let err = build_pack(spec(), bad_hash).expect_err("malformed hash refused");
        assert!(err.to_string().contains("content_hash"), "{err}");

        let uppercase = vec![PackSectionRef::with_hash(
            SectionKind::Skill,
            "s",
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD",
        )];
        assert!(
            build_pack(spec(), uppercase).is_err(),
            "non-canonical hash refused"
        );
    }

    #[test]
    fn content_hash_matches_sha256_vector() {
        let section = PackSectionRef::from_content(SectionKind::Rule, "r", b"abc");
        assert_eq!(
            section.content_hash,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha256_hex(b"abc"), section.content_hash);
    }

    #[test]
    fn manifest_hash_is_stable_across_input_order_and_content() {
        let forward = vec![
            PackSectionRef::from_content(SectionKind::Rule, "a-rule", b"one"),
            PackSectionRef::from_content(SectionKind::Skill, "b-skill", b"two"),
        ];
        let mut reversed = forward.clone();
        reversed.reverse();
        let first = build_pack(spec(), forward).expect("builds");
        let second = build_pack(spec(), reversed).expect("builds");
        assert_eq!(first, second, "builder canonicalizes section order");
        assert_eq!(first.manifest_hash(), second.manifest_hash());

        let changed = vec![
            PackSectionRef::from_content(SectionKind::Rule, "a-rule", b"one"),
            PackSectionRef::from_content(SectionKind::Skill, "b-skill", b"CHANGED"),
        ];
        let third = build_pack(spec(), changed).expect("builds");
        assert_ne!(first.manifest_hash(), third.manifest_hash());
    }

    #[test]
    fn trim_discloses_only_granted_sections() {
        let pack = sample_pack();
        let viewer = grants(&["team-payments"], &["proj-payments"]);
        let trimmed = trim_pack(&pack, &viewer, &denied(&[]), None);

        assert_eq!(
            disclosed_ids(&trimmed),
            vec!["rule-base", "skill-triage", "decision-118"]
        );
        assert_eq!(
            skipped_pairs(&trimmed),
            vec![("repo-api", SkipReason::NotGranted)]
        );
        assert_eq!(trimmed.offered(), pack.sections.len());
        assert_eq!(
            trimmed.offered(),
            trimmed.disclosed() + trimmed.skipped.len()
        );
        // The trimmed manifest keeps the pack identity, minus withheld bodies.
        assert_eq!(trimmed.pack.name, pack.name);
        assert_eq!(trimmed.pack.version, pack.version);
        assert_eq!(trimmed.pack.team_id, pack.team_id);
        assert_eq!(trimmed.pack.project_id, pack.project_id);
    }

    #[test]
    fn trim_deny_wins_over_allow() {
        let pack = sample_pack();
        let viewer = grants(&["team-payments"], &["proj-payments"]);
        let trimmed = trim_pack(&pack, &viewer, &denied(&["decision-118"]), None);
        assert_eq!(disclosed_ids(&trimmed), vec!["rule-base", "skill-triage"]);
        assert_eq!(
            skipped_pairs(&trimmed),
            vec![
                ("decision-118", SkipReason::Denied),
                ("repo-api", SkipReason::NotGranted),
            ]
        );
    }

    #[test]
    fn trim_deny_is_checked_before_coverage() {
        let pack = sample_pack();
        // No grants at all: the denied section still reports Denied, not
        // NotGranted — explicit deny is the reason of record.
        let trimmed = trim_pack(
            &pack,
            &ViewerGrants::default(),
            &denied(&["repo-api"]),
            None,
        );
        assert!(trimmed.pack.sections.is_empty());
        assert_eq!(
            skipped_pairs(&trimmed),
            vec![
                ("rule-base", SkipReason::NotGranted),
                ("skill-triage", SkipReason::NotGranted),
                ("decision-118", SkipReason::NotGranted),
                ("repo-api", SkipReason::Denied),
            ]
        );
    }

    #[test]
    fn trim_pack_scope_is_never_widened_by_section_scope() {
        // Viewer holds the section's project but not the pack's team: pack
        // membership must not widen into the pack, nor the section grant
        // rescue them past the pack gate.
        let pack = sample_pack();
        let viewer = grants(&[], &["proj-payments"]);
        let trimmed = trim_pack(&pack, &viewer, &denied(&[]), None);
        assert!(
            trimmed.pack.sections.is_empty(),
            "nothing disclosed: {trimmed:?}"
        );
        assert!(
            trimmed
                .skipped
                .iter()
                .all(|s| s.reason == SkipReason::NotGranted)
        );
    }

    #[test]
    fn trim_expired_section_and_pack_disclose_nothing_of_them() {
        let mut expiring_spec = spec();
        expiring_spec.expires_at_ms = Some(5_000);
        let pack = build_pack(
            expiring_spec,
            vec![
                PackSectionRef::from_content(SectionKind::Rule, "rule-live", b"live"),
                PackSectionRef::from_content(SectionKind::Skill, "skill-stale", b"stale")
                    .with_expires_at_ms(1_000),
            ],
        )
        .expect("builds");
        let viewer = grants(&["team-payments"], &["proj-payments"]);

        // Before any expiry instant, both sections are disclosed.
        let early = trim_pack(&pack, &viewer, &denied(&[]), Some(999));
        assert_eq!(early.disclosed(), 2);

        // At the section's expiry instant it is withheld; the pack lives on.
        let mid = trim_pack(&pack, &viewer, &denied(&[]), Some(1_000));
        assert_eq!(disclosed_ids(&mid), vec!["rule-live"]);
        assert_eq!(
            skipped_pairs(&mid),
            vec![("skill-stale", SkipReason::Expired)]
        );

        // At the pack's expiry instant nothing is disclosed.
        let late = trim_pack(&pack, &viewer, &denied(&[]), Some(5_000));
        assert!(late.pack.sections.is_empty());
        assert_eq!(
            skipped_pairs(&late),
            vec![
                ("rule-live", SkipReason::Expired),
                ("skill-stale", SkipReason::Expired),
            ]
        );
    }

    #[test]
    fn export_is_deterministic_and_canonical() {
        let pack = sample_pack();
        let viewer = grants(&["team-payments"], &["proj-payments"]);
        let trimmed = trim_pack(&pack, &viewer, &denied(&[]), None);

        let first = export_pack(&pack, &trimmed);
        let second = export_pack(&pack, &trimmed);
        assert_eq!(first, second, "same inputs export byte-identically");
        assert_eq!(
            first
                .iter()
                .map(|file| file.relative_path.as_str())
                .collect::<Vec<_>>(),
            vec!["mn-pack.json", "AGENTS.md", "PACK-INDEX.txt"]
        );

        // Section order in the source structs does not leak into the
        // export: exported sections are canonically sorted by (kind, id).
        let mut shuffled = pack.clone();
        shuffled.sections.reverse();
        let shuffled_trimmed = trim_pack(&shuffled, &viewer, &denied(&[]), None);
        assert_eq!(export_pack(&shuffled, &shuffled_trimmed), first);
    }

    #[test]
    fn export_round_trip_preserves_manifest_hash() {
        let pack = sample_pack();
        // Grants covering every section scope disclose the whole pack.
        let viewer = grants(&["team-payments"], &["proj-payments", "proj-other"]);
        let trimmed = trim_pack(&pack, &viewer, &denied(&[]), None);
        assert_eq!(trimmed.disclosed(), pack.sections.len());

        let files = export_pack(&pack, &trimmed);
        let manifest = export_file(&files, EXPORT_MANIFEST_PATH);
        let restored: ContextPack =
            serde_json::from_str(&manifest.content).expect("exported manifest parses");
        restored.validate().expect("restored pack validates");
        assert_eq!(restored, pack);
        assert_eq!(restored.manifest_hash(), pack.manifest_hash());

        // The manifest file is the canonical compact serialization — the
        // same bytes the manifest hash digests — newline-terminated.
        let canonical = serde_json::to_string(&restored).expect("pack serializes");
        assert_eq!(manifest.content, format!("{canonical}\n"));
    }

    #[test]
    fn trimmed_export_contains_only_disclosed_sections() {
        let pack = sample_pack();
        let viewer = grants(&["team-payments"], &["proj-payments"]);
        let trimmed = trim_pack(&pack, &viewer, &denied(&[]), None);
        let withheld = section_by_id(&pack, "repo-api");

        let files = export_pack(&pack, &trimmed);
        assert_eq!(files.len(), 3);
        for file in &files {
            assert!(
                !file.content.contains("repo-api"),
                "withheld id leaked into {}",
                file.relative_path
            );
            assert!(
                !file.content.contains(&withheld.content_hash),
                "withheld hash leaked into {}",
                file.relative_path
            );
            assert!(
                !file.content.contains("proj-other"),
                "withheld scope leaked into {}",
                file.relative_path
            );
        }

        let agents = export_file(&files, EXPORT_AGENTS_PATH);
        assert!(agents.content.contains("# Context pack: backend cohort"));
        assert!(agents.content.contains("- Team: team-payments"));
        assert!(agents.content.contains("- Project: proj-payments"));
        assert!(
            agents
                .content
                .contains(trimmed.pack.manifest_hash().as_str())
        );
        for section in &trimmed.pack.sections {
            assert!(agents.content.contains(section.id.as_str()));
            assert!(agents.content.contains(section.content_hash.as_str()));
        }

        let index = export_file(&files, EXPORT_INDEX_PATH);
        assert!(index.content.contains("offered: 4"));
        assert!(index.content.contains("disclosed: 3"));
        assert!(index.content.contains("withheld: 1"));

        let manifest = export_file(&files, EXPORT_MANIFEST_PATH);
        let restored: ContextPack =
            serde_json::from_str(&manifest.content).expect("exported manifest parses");
        assert_eq!(restored, trimmed.pack);
        assert_eq!(restored.manifest_hash(), trimmed.pack.manifest_hash());
    }

    #[test]
    fn export_ignores_trimmed_sections_outside_the_pack() {
        // A trimmed pack naming a section that is not in the original pack
        // cannot widen the export beyond that pack.
        let pack = sample_pack();
        let viewer = grants(&["team-payments"], &["proj-payments"]);
        let mut trimmed = trim_pack(&pack, &viewer, &denied(&[]), None);
        let injected =
            PackSectionRef::from_content(SectionKind::Rule, "injected-rule", b"not in the pack");
        trimmed.pack.sections.push(injected.clone());

        let files = export_pack(&pack, &trimmed);
        for file in &files {
            assert!(
                !file.content.contains("injected-rule"),
                "foreign section id leaked into {}",
                file.relative_path
            );
            assert!(
                !file.content.contains(&injected.content_hash),
                "foreign section hash leaked into {}",
                file.relative_path
            );
        }
        let index = export_file(&files, EXPORT_INDEX_PATH);
        assert!(index.content.contains("disclosed: 3"));
        assert!(index.content.contains("withheld: 1"));
    }

    #[test]
    fn export_of_all_withheld_trim_discloses_nothing() {
        let pack = sample_pack();
        let trimmed = trim_pack(&pack, &ViewerGrants::default(), &denied(&[]), None);
        assert!(trimmed.pack.sections.is_empty());

        let files = export_pack(&pack, &trimmed);
        assert_eq!(files.len(), 3);
        for file in &files {
            for section in &pack.sections {
                assert!(
                    !file.content.contains(section.id.as_str()),
                    "{} leaked into {}",
                    section.id,
                    file.relative_path
                );
                assert!(
                    !file.content.contains(&section.content_hash),
                    "{} hash leaked into {}",
                    section.id,
                    file.relative_path
                );
            }
        }

        let manifest = export_file(&files, EXPORT_MANIFEST_PATH);
        let restored: ContextPack =
            serde_json::from_str(&manifest.content).expect("exported manifest parses");
        assert!(restored.sections.is_empty());
        assert_eq!(restored.manifest_hash(), trimmed.pack.manifest_hash());

        let agents = export_file(&files, EXPORT_AGENTS_PATH);
        assert!(agents.content.contains("- none"));
        let index = export_file(&files, EXPORT_INDEX_PATH);
        assert!(index.content.contains("disclosed: 0"));
        assert!(index.content.contains("withheld: 4"));
    }

    fn stage_export_files(dir: &std::path::Path, files: &[ExportFile]) {
        for file in files {
            std::fs::write(dir.join(&file.relative_path), &file.content)
                .unwrap_or_else(|err| panic!("write {}: {err}", file.relative_path));
        }
    }

    fn full_export(pack: &ContextPack) -> Vec<ExportFile> {
        // Grants covering every section scope in the sample pack disclose
        // the whole pack.
        let viewer = grants(&["team-payments"], &["proj-payments", "proj-other"]);
        let trimmed = trim_pack(pack, &viewer, &denied(&[]), None);
        export_pack(pack, &trimmed)
    }

    #[test]
    fn load_round_trips_exported_pack() {
        let pack = sample_pack();
        let dir = tempfile::tempdir().expect("tempdir");
        stage_export_files(dir.path(), &full_export(&pack));

        let loaded = load_pack(dir.path()).expect("exported pack loads");
        assert_eq!(loaded, pack);
        assert_eq!(loaded.manifest_hash(), pack.manifest_hash());
        loaded.validate().expect("loaded pack validates");

        // A trimmed export loads back as exactly the disclosed subset.
        let viewer = grants(&["team-payments"], &["proj-payments"]);
        let trimmed = trim_pack(&pack, &viewer, &denied(&[]), None);
        let subset_dir = tempfile::tempdir().expect("tempdir");
        stage_export_files(subset_dir.path(), &export_pack(&pack, &trimmed));
        let loaded_subset = load_pack(subset_dir.path()).expect("trimmed export loads");
        assert_eq!(loaded_subset, trimmed.pack);
        assert_eq!(loaded_subset.manifest_hash(), trimmed.pack.manifest_hash());
    }

    #[test]
    fn load_rejects_tampered_manifest_hash() {
        let pack = sample_pack();

        // Tamper with the hash recorded in the index: still well-formed
        // hex, no longer the manifest's hash.
        let dir = tempfile::tempdir().expect("tempdir");
        stage_export_files(dir.path(), &full_export(&pack));
        let index_path = dir.path().join(EXPORT_INDEX_PATH);
        let index = std::fs::read_to_string(&index_path).expect("index reads");
        let tampered_index = index.replace(&pack.manifest_hash(), &"0".repeat(64));
        assert_ne!(tampered_index, index);
        std::fs::write(&index_path, tampered_index).expect("index rewrites");

        let err = load_pack(dir.path()).expect_err("tampered recorded hash refused");
        let message = format!("{err:#}");
        assert!(message.contains("manifest hash mismatch"), "{message}");

        // Rewrite the manifest itself without updating the index: the
        // edited manifest no longer hashes to the recorded hash.
        let dir = tempfile::tempdir().expect("tempdir");
        stage_export_files(dir.path(), &full_export(&pack));
        let manifest_path = dir.path().join(EXPORT_MANIFEST_PATH);
        let manifest = std::fs::read_to_string(&manifest_path).expect("manifest reads");
        let tampered_manifest = manifest.replace("backend cohort", "tampered cohort");
        assert_ne!(tampered_manifest, manifest);
        std::fs::write(&manifest_path, tampered_manifest).expect("manifest rewrites");

        let err = load_pack(dir.path()).expect_err("tampered manifest refused");
        let message = format!("{err:#}");
        assert!(message.contains("manifest hash mismatch"), "{message}");
    }

    #[test]
    fn load_rejects_noncanonical_manifest_bytes() {
        // The same sections in a different order are not the canonical
        // export serialization the manifest hash digests.
        let pack = sample_pack();
        let dir = tempfile::tempdir().expect("tempdir");
        stage_export_files(dir.path(), &full_export(&pack));
        let manifest_path = dir.path().join(EXPORT_MANIFEST_PATH);
        let manifest = std::fs::read_to_string(&manifest_path).expect("manifest reads");
        let mut value: serde_json::Value =
            serde_json::from_str(&manifest).expect("manifest parses");
        let sections = value
            .as_object_mut()
            .expect("manifest is an object")
            .get_mut("sections")
            .expect("manifest has sections")
            .as_array_mut()
            .expect("sections is an array");
        sections.reverse();
        std::fs::write(
            &manifest_path,
            format!(
                "{}\n",
                serde_json::to_string(&value).expect("manifest serializes")
            ),
        )
        .expect("manifest rewrites");

        let err = load_pack(dir.path()).expect_err("non-canonical manifest refused");
        let message = format!("{err:#}");
        assert!(message.contains("manifest hash mismatch"), "{message}");
    }

    #[test]
    fn load_trimmed_withholds_denied_section() {
        let pack = sample_pack();
        let dir = tempfile::tempdir().expect("tempdir");
        stage_export_files(dir.path(), &full_export(&pack));

        let viewer = grants(&["team-payments"], &["proj-payments"]);
        let trimmed = load_pack_trimmed(dir.path(), &viewer, &denied(&["decision-118"]), None)
            .expect("trimmed load succeeds");
        assert_eq!(disclosed_ids(&trimmed), vec!["rule-base", "skill-triage"]);
        assert_eq!(
            skipped_pairs(&trimmed),
            vec![
                ("decision-118", SkipReason::Denied),
                ("repo-api", SkipReason::NotGranted),
            ]
        );
        assert_eq!(trimmed.offered(), pack.sections.len());

        // The denied section is withheld by the trim, not removed from
        // disk: an untrimmed load of the same directory still carries it.
        let loaded = load_pack(dir.path()).expect("exported pack loads");
        assert_eq!(
            section_by_id(&loaded, "decision-118").kind,
            SectionKind::Decision
        );
    }

    #[test]
    fn load_missing_manifest_names_the_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let err = load_pack(dir.path()).expect_err("missing manifest refused");
        let message = format!("{err:#}");
        assert!(message.contains("cannot read pack manifest"), "{message}");
        assert!(message.contains(EXPORT_MANIFEST_PATH), "{message}");
    }

    #[test]
    fn load_malformed_json_and_unknown_schema_are_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join(EXPORT_MANIFEST_PATH), "{not json").expect("write");
        let err = load_pack(dir.path()).expect_err("malformed JSON refused");
        let message = format!("{err:#}");
        assert!(
            message.contains("malformed pack manifest JSON"),
            "{message}"
        );

        // Unknown schema: well-formed JSON for a manifest this build must
        // not half-understand.
        let pack = sample_pack();
        let mut value = serde_json::to_value(&pack).expect("pack converts");
        value["schema"] = serde_json::json!("mn-pack/9");
        let unknown_schema_dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            unknown_schema_dir.path().join(EXPORT_MANIFEST_PATH),
            format!(
                "{}\n",
                serde_json::to_string(&value).expect("value serializes")
            ),
        )
        .expect("write");
        let err = load_pack(unknown_schema_dir.path()).expect_err("unknown schema refused");
        let message = format!("{err:#}");
        assert!(message.contains("invalid pack manifest"), "{message}");
        assert!(message.contains("mn-pack/9"), "{message}");
    }

    #[test]
    fn load_refuses_export_that_disclosed_nothing() {
        // An all-withheld export has an empty section list, which does not
        // pass validation; loading it is an error, not an empty pack.
        let pack = sample_pack();
        let trimmed = trim_pack(&pack, &ViewerGrants::default(), &denied(&[]), None);
        let dir = tempfile::tempdir().expect("tempdir");
        stage_export_files(dir.path(), &export_pack(&pack, &trimmed));

        let err = load_pack(dir.path()).expect_err("empty exported pack refused");
        let message = format!("{err:#}");
        assert!(message.contains("invalid pack manifest"), "{message}");
        assert!(message.contains("at least one section"), "{message}");
    }

    #[test]
    fn write_then_verify_round_trips_export() {
        let pack = sample_pack();
        let base = tempfile::tempdir().expect("tempdir");
        // The export directory does not exist yet: publishing creates it.
        let dir = base.path().join("export");
        let files = full_export(&pack);

        let report = write_export(&dir, &files).expect("fresh export writes");
        assert_eq!(
            report.written,
            vec![
                EXPORT_MANIFEST_PATH.to_string(),
                EXPORT_AGENTS_PATH.to_string(),
                EXPORT_INDEX_PATH.to_string(),
            ]
        );
        assert!(report.unchanged.is_empty(), "{report:?}");
        assert!(!report.has_conflicts(), "{report:?}");
        for file in &files {
            let on_disk = std::fs::read_to_string(dir.join(&file.relative_path))
                .unwrap_or_else(|err| panic!("read {}: {err}", file.relative_path));
            assert_eq!(on_disk, file.content, "{}", file.relative_path);
        }

        let verified = verify_export_dir(&dir).expect("written export verifies");
        assert_eq!(verified, pack);
        assert_eq!(verified.manifest_hash(), pack.manifest_hash());

        // Publishing the identical revision again writes nothing and
        // reports every file unchanged — it is not a conflict.
        let rerun = write_export(&dir, &files).expect("identical re-export succeeds");
        assert!(rerun.written.is_empty(), "{rerun:?}");
        assert_eq!(
            rerun.unchanged,
            vec![
                EXPORT_MANIFEST_PATH.to_string(),
                EXPORT_AGENTS_PATH.to_string(),
                EXPORT_INDEX_PATH.to_string(),
            ]
        );
        assert!(!rerun.has_conflicts(), "{rerun:?}");
        assert_eq!(verify_export_dir(&dir).expect("still verifies"), pack);
    }

    #[test]
    fn write_rejects_escape_and_absolute_paths_without_writing() {
        let base = tempfile::tempdir().expect("tempdir");
        let dir = base.path().join("export");
        let good = ExportFile {
            relative_path: "good.txt".to_string(),
            content: "good\n".to_string(),
        };

        // `..` escape: refused before anything is written, including the
        // well-formed file planned ahead of it.
        let escape = ExportFile {
            relative_path: "../evil.txt".to_string(),
            content: "evil\n".to_string(),
        };
        let err = write_export(&dir, &[good.clone(), escape]).expect_err("escaping path refused");
        let message = format!("{err:#}");
        assert!(message.contains("escapes"), "{message}");
        assert!(message.contains("evil.txt"), "{message}");
        assert!(!base.path().join("evil.txt").exists());
        assert!(!dir.join("good.txt").exists());

        // A backslash `..` segment is an escape too, on every platform.
        let backslash_escape = ExportFile {
            relative_path: "..\\evil-backslash.txt".to_string(),
            content: "evil\n".to_string(),
        };
        let err = write_export(&dir, &[backslash_escape]).expect_err("backslash escape refused");
        let message = format!("{err:#}");
        assert!(message.contains("escapes"), "{message}");
        assert!(!base.path().join("evil-backslash.txt").exists());

        // An absolute path names a location outside the export directory.
        let absolute_target = base.path().join("absolute-evil.txt");
        let absolute = ExportFile {
            relative_path: absolute_target.display().to_string(),
            content: "evil\n".to_string(),
        };
        let err = write_export(&dir, &[absolute]).expect_err("absolute path refused");
        let message = format!("{err:#}");
        assert!(message.contains("absolute"), "{message}");
        assert!(!absolute_target.exists());
        assert!(!dir.join("good.txt").exists());
    }

    #[test]
    fn write_conflict_refuses_and_writes_nothing() {
        let pack = sample_pack();
        let dir = tempfile::tempdir().expect("tempdir");
        let files = full_export(&pack);

        // Pre-existing state: one differing file (the conflict) and one
        // byte-identical file (unchanged). Neither may be modified, and
        // the remaining planned file must not be created at all — the
        // publish is refused as a whole, never a mixed revision.
        std::fs::write(
            dir.path().join(EXPORT_AGENTS_PATH),
            "pre-existing different content\n",
        )
        .expect("pre-write agents");
        std::fs::write(
            dir.path().join(EXPORT_INDEX_PATH),
            &export_file(&files, EXPORT_INDEX_PATH).content,
        )
        .expect("pre-write identical index");

        let report = write_export(dir.path(), &files).expect("conflict is reported, not an Err");
        assert!(report.has_conflicts(), "{report:?}");
        assert_eq!(report.conflicts, vec![EXPORT_AGENTS_PATH.to_string()]);
        assert!(report.written.is_empty(), "{report:?}");
        assert_eq!(report.unchanged, vec![EXPORT_INDEX_PATH.to_string()]);

        assert_eq!(
            std::fs::read_to_string(dir.path().join(EXPORT_AGENTS_PATH))
                .expect("agents still reads"),
            "pre-existing different content\n",
            "conflicting file must be untouched"
        );
        assert!(
            !dir.path().join(EXPORT_MANIFEST_PATH).exists(),
            "non-conflicting planned file must not be written on a refused publish"
        );
    }

    #[test]
    fn write_supports_nested_relative_paths() {
        let base = tempfile::tempdir().expect("tempdir");
        let dir = base.path().join("export");
        let files = vec![ExportFile {
            relative_path: "sub/dir/note.txt".to_string(),
            content: "nested\n".to_string(),
        }];
        let report = write_export(&dir, &files).expect("nested export writes");
        assert_eq!(report.written, vec!["sub/dir/note.txt".to_string()]);
        assert_eq!(
            std::fs::read_to_string(dir.join("sub/dir/note.txt")).expect("nested file reads"),
            "nested\n"
        );
    }

    #[test]
    fn verify_rejects_tampered_agents_hash() {
        let pack = sample_pack();
        let dir = tempfile::tempdir().expect("tempdir");
        stage_export_files(dir.path(), &full_export(&pack));

        let agents_path = dir.path().join(EXPORT_AGENTS_PATH);
        let agents = std::fs::read_to_string(&agents_path).expect("agents reads");
        let tampered = agents.replace(&pack.manifest_hash(), &"0".repeat(64));
        assert_ne!(tampered, agents);
        std::fs::write(&agents_path, tampered).expect("agents rewrites");

        // Loading alone does not consult the agents projection; verifying
        // the directory does, and the recorded hash no longer matches
        // the recomputed manifest hash.
        assert!(load_pack(dir.path()).is_ok());
        let err = verify_export_dir(dir.path()).expect_err("tampered agents hash refused");
        let message = format!("{err:#}");
        assert!(message.contains("manifest hash mismatch"), "{message}");
        assert!(message.contains(EXPORT_AGENTS_PATH), "{message}");
    }

    #[test]
    fn verify_allows_manifest_only_directory() {
        // The agents/index hash checks apply only where those files are
        // present; a manifest-only directory still verifies.
        let pack = sample_pack();
        let dir = tempfile::tempdir().expect("tempdir");
        let files = full_export(&pack);
        stage_export_files(
            dir.path(),
            std::slice::from_ref(export_file(&files, EXPORT_MANIFEST_PATH)),
        );
        let verified = verify_export_dir(dir.path()).expect("manifest-only export verifies");
        assert_eq!(verified, pack);
    }

    fn sample_bodies() -> std::collections::HashMap<String, Vec<u8>> {
        [
            ("rule-base", b"always run tests".to_vec()),
            ("skill-triage", b"skill body".to_vec()),
            ("decision-118", b"ship weekly".to_vec()),
            ("repo-api", b"repo pointer".to_vec()),
        ]
        .into_iter()
        .map(|(id, body)| (id.to_string(), body))
        .collect()
    }

    fn apply_skip_pairs(plan: &ApplyPlan) -> Vec<(&str, ApplySkipReason)> {
        plan.skipped
            .iter()
            .map(|s| (s.id.as_str(), s.reason))
            .collect()
    }

    fn full_sample_plan() -> (ContextPack, TrimmedPack, ApplyPlan) {
        let pack = sample_pack();
        let viewer = grants(&["team-payments"], &["proj-payments"]);
        let trimmed = trim_pack(&pack, &viewer, &denied(&[]), None);
        let bodies = sample_bodies();
        let plan = plan_apply(&trimmed, &|section: &PackSectionRef| {
            bodies.get(&section.id).cloned()
        });
        (pack, trimmed, plan)
    }

    #[test]
    fn plan_apply_verifies_hashes_and_reconciles() {
        let pack = sample_pack();
        let viewer = grants(&["team-payments"], &["proj-payments"]);
        let trimmed = trim_pack(&pack, &viewer, &denied(&[]), None);

        // The skill body was tampered with after pinning; the decision body
        // cannot be fetched at all. Neither may be planned, let alone applied.
        let mut bodies = sample_bodies();
        bodies.insert("skill-triage".to_string(), b"tampered skill".to_vec());
        bodies.remove("decision-118");

        let plan = plan_apply(&trimmed, &|section: &PackSectionRef| {
            bodies.get(&section.id).cloned()
        });
        assert_eq!(plan.pack_name, pack.name);
        assert_eq!(plan.pack_version, pack.version);
        assert_eq!(plan.pack_manifest_hash, trimmed.pack.manifest_hash());
        assert_eq!(plan.trim_skipped, 1, "repo-api was withheld by the trim");
        assert_eq!(plan.offered(), trimmed.disclosed());
        assert_eq!(plan.offered(), plan.items.len() + plan.skipped.len());
        assert_eq!(
            apply_skip_pairs(&plan),
            vec![
                ("skill-triage", ApplySkipReason::HashMismatch),
                ("decision-118", ApplySkipReason::BodyMissing),
            ]
        );
        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].id, "rule-base");
        assert_eq!(plan.items[0].kind, SectionKind::Rule);
        assert_eq!(plan.items[0].content, "always run tests");
        assert_eq!(
            plan.items[0].content_hash,
            section_by_id(&pack, "rule-base").content_hash
        );

        // Applying the plan proposes only the verified body.
        let engine = MemoryEngine::open_in_memory().expect("in-memory vault");
        let report = apply_pack(&engine, &plan).expect("plan applies");
        assert_eq!(report.created_count(), 1);
        let waiting = engine
            .list_proposals(Some("proposed"), now_ms())
            .expect("proposals list");
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].content, "always run tests");
    }

    #[test]
    fn plan_apply_refuses_non_utf8_empty_and_hashless_bodies() {
        let pack = build_pack(
            spec(),
            vec![
                PackSectionRef::from_content(SectionKind::Rule, "rule-binary", &[0xff, 0x00, 0xfe]),
                PackSectionRef::from_content(SectionKind::Skill, "skill-blank", b"   "),
                PackSectionRef::from_content(SectionKind::Decision, "decision-ok", b"ship weekly"),
            ],
        )
        .expect("pack builds");
        let viewer = grants(&["team-payments"], &["proj-payments"]);
        let mut trimmed = trim_pack(&pack, &viewer, &denied(&[]), None);
        assert_eq!(trimmed.disclosed(), 3);

        let bodies: std::collections::HashMap<String, Vec<u8>> = [
            ("rule-binary", vec![0xff, 0x00, 0xfe]),
            ("skill-blank", b"   ".to_vec()),
            ("decision-ok", b"ship weekly".to_vec()),
            ("conn-hashless", b"anything".to_vec()),
        ]
        .into_iter()
        .map(|(id, body)| (id.to_string(), body))
        .collect();

        // A hand-built ref whose pinned hash is not canonical can never be
        // verified, whatever body the callback returns for it.
        trimmed.pack.sections.push(PackSectionRef::with_hash(
            SectionKind::Connection,
            "conn-hashless",
            "not-a-hash",
        ));

        let plan = plan_apply(&trimmed, &|section: &PackSectionRef| {
            bodies.get(&section.id).cloned()
        });
        assert_eq!(plan.offered(), 4);
        assert_eq!(plan.offered(), plan.items.len() + plan.skipped.len());
        assert_eq!(
            apply_skip_pairs(&plan),
            vec![
                ("rule-binary", ApplySkipReason::NonUtf8),
                ("skill-blank", ApplySkipReason::EmptyContent),
                ("conn-hashless", ApplySkipReason::HashMissing),
            ]
        );
        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].id, "decision-ok");
        assert_eq!(plan.items[0].content, "ship weekly");
    }

    #[test]
    fn apply_pack_creates_proposals_invisible_until_accepted() {
        let (_pack, _trimmed, plan) = full_sample_plan();
        assert_eq!(plan.items.len(), 3);
        assert!(plan.skipped.is_empty(), "{plan:?}");

        let engine = MemoryEngine::open_in_memory().expect("in-memory vault");
        let now = now_ms();
        // Planning is the dry run: nothing has been written yet.
        assert!(
            engine
                .list_proposals(Some("proposed"), now)
                .expect("proposals list")
                .is_empty(),
            "plan_apply alone must not write"
        );

        let report = apply_pack(&engine, &plan).expect("plan applies");
        assert_eq!(report.offered(), 3);
        assert_eq!(
            report.offered(),
            report.created_count() + report.joined_count() + report.skipped.len()
        );
        assert_eq!(report.created_count(), 3);
        assert_eq!(report.joined_count(), 0);
        let created = report.created_ids();
        assert_eq!(created.len(), 3);
        let unique: BTreeSet<i64> = created.iter().copied().collect();
        assert_eq!(unique.len(), 3, "each proposal has its own id");

        let waiting = engine
            .list_proposals(Some("proposed"), now_ms())
            .expect("proposals list");
        assert_eq!(waiting.len(), 3);
        for proposal in &waiting {
            assert_eq!(proposal.entity_name, "pack:backend-cohort");
            assert_eq!(proposal.status, "proposed");
            assert!(
                proposal
                    .provenance
                    .contains("\"source_kind\":\"context-pack\"")
            );
            assert!(
                proposal
                    .provenance
                    .contains("\"pack_name\":\"backend cohort\"")
            );
        }
        let by_content = |content: &str| {
            waiting
                .iter()
                .find(|p| p.content == content)
                .unwrap_or_else(|| panic!("no proposal with content {content:?}"))
        };
        assert_eq!(by_content("always run tests").kind, "fact");
        let decision = by_content("ship weekly");
        assert_eq!(decision.kind, "decision");
        assert!(
            decision
                .provenance
                .contains("\"section_id\":\"decision-118\"")
        );
        assert!(
            decision
                .provenance
                .contains(&section_by_id(&_pack, "decision-118").content_hash)
        );

        // Invisible until accepted: observation search sees none of it.
        let after = now_ms();
        assert!(
            engine
                .search_observations("always", 10, after)
                .expect("search")
                .is_empty(),
            "unaccepted pack content must not surface in search"
        );
        assert!(
            engine
                .search_observations("weekly", 10, after)
                .expect("search")
                .is_empty()
        );

        // Accepting one proposal makes exactly that one visible.
        let rule_id = report.proposals[0].proposal_id;
        assert_eq!(report.proposals[0].id, "rule-base");
        engine
            .accept_proposal(rule_id, "tester", after)
            .expect("acceptance");
        let hits = engine
            .search_observations("always", 10, now_ms())
            .expect("search after acceptance");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].0.content, "always run tests");
        assert!(
            engine
                .search_observations("weekly", 10, now_ms())
                .expect("search")
                .is_empty(),
            "still-unaccepted sections stay invisible"
        );
    }

    #[test]
    fn reapplying_a_plan_joins_proposals_without_duplicates() {
        let (_pack, _trimmed, plan) = full_sample_plan();
        let engine = MemoryEngine::open_in_memory().expect("in-memory vault");

        let first = apply_pack(&engine, &plan).expect("first apply");
        assert_eq!(first.created_count(), 3);
        assert_eq!(first.joined_count(), 0);

        let second = apply_pack(&engine, &plan).expect("second apply");
        assert_eq!(second.created_count(), 0);
        assert_eq!(second.joined_count(), 3);
        assert_eq!(
            second.joined_ids(),
            first.created_ids(),
            "re-apply joins the same waiting proposals"
        );
        assert_eq!(
            second
                .proposals
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec!["rule-base", "skill-triage", "decision-118"]
        );

        let waiting = engine
            .list_proposals(Some("proposed"), now_ms())
            .expect("proposals list");
        assert_eq!(waiting.len(), 3, "no duplicate proposals were created");
    }
}
