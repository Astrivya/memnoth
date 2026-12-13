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
//! Nothing here does I/O and nothing is wired to a verb, the TUI or the MCP
//! surface yet. [`build_pack`] validates and canonically orders a manifest,
//! [`ContextPack::validate`] re-checks any manifest (built or received),
//! [`trim_pack`] is the trim-before-disclosure step a later apply/preview
//! slice runs against the viewer's live grants, and [`export_pack`] projects
//! a trimmed pack into portable files (canonical manifest JSON, an
//! `AGENTS.md` rendering and a plain-text index) carrying references and
//! hashes only — never section bodies, and never a withheld section's id.

use std::collections::{BTreeSet, HashSet};

use anyhow::{Result, ensure};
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
}
