//! Governed organisation memory: pure types, permission trim and answer receipts.
//!
//! This module is the slice-1 core. It owns no storage and performs no I/O:
//! callers supply the candidate entries, the viewer's grants and the deny
//! rules, and this module decides which entries the viewer may see and
//! accounts for the rest.
//!
//! # Epistemic class and trust state are distinct axes
//!
//! Every entry carries exactly one epistemic class — where the claim came
//! from — and exactly one trust state — how far it has been reviewed. The two
//! are never merged into one label: a derived entry can be verified, a
//! declared entry can be never reviewed, and neither fact implies the other.
//!
//! # Trim semantics
//!
//! [`trim_for_viewer`] is deny-wins and fail-closed:
//!
//! * Any matching deny rule excludes the entry, however broad the allow.
//! * With no matching grant (or no grants at all) the entry is excluded.
//! * Scope narrows org > team > project. An organisation grant admits every
//!   entry in that organisation; a team grant admits team entries and project
//!   entries belonging to that team; a project grant admits only that project.
//!   A narrower grant never admits a broader entry.
//! * Input order is preserved in the visible result.
//!
//! Expiry is carried on the entry, not applied here. Expired entries are
//! demoted by later slices, never silently deleted by the trim, so this
//! function has no clock and stays deterministic.
//!
//! # Receipt accounting
//!
//! [`answer_with_receipts`] returns an [`OrgAnswer`] whose counts always
//! satisfy `offered == visible + skipped`. The receipt digest covers the
//! visible entries and the counts only: skipped entries contribute their
//! count, never their id, content or scope, so a receipt cannot be used to
//! probe what was withheld.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Where a claim came from. One class per entry, kept distinct from trust.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpistemicClass {
    /// Human-authored source material imported with its source, owner and
    /// timestamp attached.
    Declared,
    /// Computed from repository, history or session evidence.
    Derived,
    /// A recorded decision.
    Decided,
}

impl EpistemicClass {
    /// The stable wire label for this class.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Declared => "declared",
            Self::Derived => "derived",
            Self::Decided => "decided",
        }
    }
}

/// How far an entry has been reviewed. One state per entry, kept distinct
/// from its epistemic class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustState {
    /// A named verifier re-attested this entry.
    Verified,
    /// Reviewed (or demoted after review) and currently not trusted.
    Unverified,
    /// Nobody has ever reviewed this entry.
    NeverReviewed,
}

impl TrustState {
    /// The stable wire label for this state.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Unverified => "unverified",
            Self::NeverReviewed => "never_reviewed",
        }
    }

    /// Whether this entry currently carries a verifier's attestation.
    #[must_use]
    pub fn is_verified(&self) -> bool {
        matches!(self, Self::Verified)
    }
}

/// The breadth of a [`BrainScopeRef`]. Organisation is broadest, project is
/// narrowest; a grant of one breadth never widens to admit a broader entry,
/// while a deny of one breadth covers every narrower entry inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeLevel {
    Org,
    Team,
    Project,
}

impl ScopeLevel {
    /// The stable wire label for this level.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Org => "org",
            Self::Team => "team",
            Self::Project => "project",
        }
    }
}

/// The organisation, team and project an entry or a grant belongs to.
///
/// `org_id` is always present. `team_id` and `project_id` narrow the scope:
/// both absent is an organisation scope, a team alone is a team scope, and a
/// project (with or without a team) is a project scope.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BrainScopeRef {
    pub org_id: String,
    pub team_id: Option<String>,
    pub project_id: Option<String>,
}

impl BrainScopeRef {
    /// An organisation-wide scope.
    pub fn org(org_id: impl Into<String>) -> Self {
        Self {
            org_id: org_id.into(),
            team_id: None,
            project_id: None,
        }
    }

    /// A team scope inside an organisation.
    pub fn team(org_id: impl Into<String>, team_id: impl Into<String>) -> Self {
        Self {
            org_id: org_id.into(),
            team_id: Some(team_id.into()),
            project_id: None,
        }
    }

    /// A project scope inside a team.
    pub fn project(
        org_id: impl Into<String>,
        team_id: impl Into<String>,
        project_id: impl Into<String>,
    ) -> Self {
        Self {
            org_id: org_id.into(),
            team_id: Some(team_id.into()),
            project_id: Some(project_id.into()),
        }
    }

    /// The breadth of this scope.
    #[must_use]
    pub fn level(&self) -> ScopeLevel {
        if self.project_id.is_some() {
            ScopeLevel::Project
        } else if self.team_id.is_some() {
            ScopeLevel::Team
        } else {
            ScopeLevel::Org
        }
    }

    /// Whether a grant at this scope admits an entry at `entry_scope`.
    ///
    /// The organisation must match. An organisation grant then admits any
    /// entry in the organisation, a team grant admits team and project
    /// entries of that team, and a project grant admits only that project.
    #[must_use]
    pub fn admits(&self, entry_scope: &Self) -> bool {
        if self.org_id != entry_scope.org_id {
            return false;
        }
        match self.level() {
            ScopeLevel::Org => true,
            ScopeLevel::Team => {
                entry_scope.level() != ScopeLevel::Org
                    && entry_scope.team_id.is_some()
                    && entry_scope.team_id == self.team_id
            }
            ScopeLevel::Project => {
                entry_scope.level() == ScopeLevel::Project
                    && entry_scope.project_id == self.project_id
                    && teams_compatible(&self.team_id, &entry_scope.team_id)
            }
        }
    }

    /// Whether a deny at this scope covers an entry at `entry_scope`.
    ///
    /// The organisation must match. An organisation deny covers the whole
    /// organisation, a team deny covers that team's team and project
    /// entries, and a project deny covers only that project.
    #[must_use]
    pub fn covers(&self, entry_scope: &Self) -> bool {
        if self.org_id != entry_scope.org_id {
            return false;
        }
        match self.level() {
            ScopeLevel::Org => true,
            ScopeLevel::Team => {
                entry_scope.team_id.is_some() && entry_scope.team_id == self.team_id
            }
            ScopeLevel::Project => {
                entry_scope.level() == ScopeLevel::Project
                    && entry_scope.project_id == self.project_id
                    && teams_compatible(&self.team_id, &entry_scope.team_id)
            }
        }
    }
}

/// Two optional team ids are compatible when they do not contradict: either
/// side may leave the team unset (an organisation-owned project), and when
/// both are set they must agree.
fn teams_compatible(grant_team: &Option<String>, entry_team: &Option<String>) -> bool {
    match (grant_team, entry_team) {
        (Some(grant), Some(entry)) => grant == entry,
        _ => true,
    }
}

/// A citable pointer at the evidence behind an entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceRef {
    /// The citation as it should be shown, naming its source.
    pub reference: String,
    /// An optional content digest of the cited material.
    pub digest: Option<String>,
}

impl EvidenceRef {
    /// A citation without a digest.
    pub fn new(reference: impl Into<String>) -> Self {
        Self {
            reference: reference.into(),
            digest: None,
        }
    }
}

/// One governed memory entry: a claim, where it came from, how far it is
/// trusted, who owns it and what evidence backs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrgEntry {
    /// Stable identifier for this entry.
    pub id: String,
    /// The claim itself.
    pub content: String,
    /// Where the claim came from.
    pub epistemic_class: EpistemicClass,
    /// How far the claim has been reviewed.
    pub trust_state: TrustState,
    /// Who owns the truth of this entry and receives its review queue items.
    /// Ownership routes verification; it is not itself an access grant.
    pub owner: String,
    /// Who last attested this entry, when the trust state records one.
    pub verifier: Option<String>,
    /// When the last attestation happened, in milliseconds since the Unix
    /// epoch.
    pub verified_at_ms: Option<i64>,
    /// When this entry expires, in milliseconds since the Unix epoch.
    /// Absent means it does not expire. Expiry demotes; it never deletes.
    pub expires_at_ms: Option<i64>,
    /// Citations backing the claim.
    pub evidence_refs: Vec<EvidenceRef>,
    /// The organisation, team or project this entry belongs to.
    pub scope: BrainScopeRef,
}

impl OrgEntry {
    /// Whether this entry has expired at `now_ms` (milliseconds since the
    /// Unix epoch). Entries without an expiry never expire. The trim does
    /// not consult this; it is the caller's demotion signal.
    #[must_use]
    pub fn is_expired_at(&self, now_ms: i64) -> bool {
        self.expires_at_ms.is_some_and(|expires| expires <= now_ms)
    }
}

/// One allow grant: the scope it admits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewerGrant {
    pub scope: BrainScopeRef,
}

impl ViewerGrant {
    pub fn new(scope: BrainScopeRef) -> Self {
        Self { scope }
    }
}

impl From<BrainScopeRef> for ViewerGrant {
    fn from(scope: BrainScopeRef) -> Self {
        Self { scope }
    }
}

/// One explicit deny. A matching deny wins over every allow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DenyRule {
    /// The scope this deny covers.
    pub scope: BrainScopeRef,
    /// When set, the deny applies only to the named entry (still within
    /// `scope`); when absent it applies to every covered entry.
    pub entry_id: Option<String>,
}

impl DenyRule {
    /// A deny covering every entry in `scope`.
    pub fn new(scope: BrainScopeRef) -> Self {
        Self {
            scope,
            entry_id: None,
        }
    }

    /// A deny covering only `entry_id` within `scope`.
    pub fn for_entry(scope: BrainScopeRef, entry_id: impl Into<String>) -> Self {
        Self {
            scope,
            entry_id: Some(entry_id.into()),
        }
    }

    /// Whether this deny applies to `entry`.
    #[must_use]
    pub fn applies_to(&self, entry: &OrgEntry) -> bool {
        self.scope.covers(&entry.scope)
            && self
                .entry_id
                .as_ref()
                .is_none_or(|entry_id| entry_id == &entry.id)
    }
}

/// The viewer on whose behalf an answer is assembled: their grants and the
/// deny rules that apply to them, already resolved by the caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewer {
    pub viewer_id: String,
    pub grants: Vec<ViewerGrant>,
    pub deny_rules: Vec<DenyRule>,
}

impl Viewer {
    pub fn new(
        viewer_id: impl Into<String>,
        grants: Vec<ViewerGrant>,
        deny_rules: Vec<DenyRule>,
    ) -> Self {
        Self {
            viewer_id: viewer_id.into(),
            grants,
            deny_rules,
        }
    }
}

/// Which trust states a question admits. The default admits verified and
/// unverified entries; never-reviewed entries need the explicit `All` dial.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrievalDial {
    /// Only verified entries.
    VerifiedOnly,
    /// Verified and unverified entries. The default.
    #[default]
    VerifiedAndUnreviewed,
    /// Every trust state.
    All,
}

impl RetrievalDial {
    /// The stable wire label for this dial.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::VerifiedOnly => "verified_only",
            Self::VerifiedAndUnreviewed => "verified_and_unreviewed",
            Self::All => "all",
        }
    }

    /// Whether this dial admits an entry in `trust_state`.
    #[must_use]
    pub fn allows(&self, trust_state: TrustState) -> bool {
        match self {
            Self::VerifiedOnly => trust_state.is_verified(),
            Self::VerifiedAndUnreviewed => trust_state != TrustState::NeverReviewed,
            Self::All => true,
        }
    }
}

/// A question put to the governed memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrgQuestion {
    pub text: String,
    pub dial: RetrievalDial,
}

impl OrgQuestion {
    /// A question at the default dial.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            dial: RetrievalDial::default(),
        }
    }

    /// A question at an explicit dial.
    pub fn with_dial(text: impl Into<String>, dial: RetrievalDial) -> Self {
        Self {
            text: text.into(),
            dial,
        }
    }
}

/// The visible answer plus its receipt accounting.
///
/// `offered_count == visible_count + skipped_count` always holds, and
/// `visible_count == entries.len()`. Skipped entries are represented by
/// their count alone; nothing here names them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrgAnswer {
    /// The entries the viewer may see, in input order.
    pub entries: Vec<OrgEntry>,
    /// How many entries were offered.
    pub offered_count: usize,
    /// How many entries are visible.
    pub visible_count: usize,
    /// How many offered entries were skipped (permission trim, plus dial
    /// filtering when the answer came from [`answer_question`]).
    pub skipped_count: usize,
    /// The dial that shaped this answer, or `None` when no dial was applied.
    pub dial: Option<RetrievalDial>,
    /// SHA-256 (hex) over the counts, the dial and the visible entries.
    /// Withheld entries affect only the counts, never the digest input.
    pub receipt_digest: String,
}

impl OrgAnswer {
    /// Whether the accounting invariant holds for this answer.
    #[must_use]
    pub fn accounting_holds(&self) -> bool {
        self.offered_count == self.visible_count + self.skipped_count
            && self.visible_count == self.entries.len()
    }
}

/// Whether `entry` survives the deny list and is admitted by some grant.
/// Deny is checked first: any matching deny excludes, regardless of allows.
fn is_visible(entry: &OrgEntry, viewer_grants: &[ViewerGrant], deny_rules: &[DenyRule]) -> bool {
    if deny_rules.iter().any(|deny| deny.applies_to(entry)) {
        return false;
    }
    viewer_grants
        .iter()
        .any(|grant| grant.scope.admits(&entry.scope))
}

/// Trim `entries` to what a viewer holding `viewer_grants` may see, under
/// `deny_rules`.
///
/// Deny-wins, fail-closed, order-preserving. Returns the visible entries
/// (borrowed from the input) and the number skipped. The counts always
/// satisfy `entries.len() == visible.len() + skipped`.
pub fn trim_for_viewer<'a>(
    entries: &'a [OrgEntry],
    viewer_grants: &[ViewerGrant],
    deny_rules: &[DenyRule],
) -> (Vec<&'a OrgEntry>, usize) {
    let mut visible = Vec::with_capacity(entries.len());
    let mut skipped = 0usize;
    for entry in entries {
        if is_visible(entry, viewer_grants, deny_rules) {
            visible.push(entry);
        } else {
            skipped += 1;
        }
    }
    (visible, skipped)
}

/// Assemble an answer for `viewer` from `entries`, applying the permission
/// trim and recording the receipt accounting. No dial is applied; every
/// permitted entry is visible.
pub fn answer_with_receipts(entries: &[OrgEntry], viewer: &Viewer) -> OrgAnswer {
    let (visible, skipped) = trim_for_viewer(entries, &viewer.grants, &viewer.deny_rules);
    assemble_answer(entries.len(), visible, skipped, None)
}

/// Assemble an answer to `question` for `viewer`: permission trim first,
/// then the question's dial over the survivors. Entries removed by either
/// step are counted in `skipped_count`; neither step names them.
pub fn answer_question(question: &OrgQuestion, entries: &[OrgEntry], viewer: &Viewer) -> OrgAnswer {
    let (permitted, trim_skipped) = trim_for_viewer(entries, &viewer.grants, &viewer.deny_rules);
    let mut dial_skipped = 0usize;
    let mut visible = Vec::with_capacity(permitted.len());
    for entry in permitted {
        if question.dial.allows(entry.trust_state) {
            visible.push(entry);
        } else {
            dial_skipped += 1;
        }
    }
    assemble_answer(
        entries.len(),
        visible,
        trim_skipped + dial_skipped,
        Some(question.dial),
    )
}

/// Build an owned answer from borrowed visible entries and stamp its digest.
fn assemble_answer(
    offered_count: usize,
    visible: Vec<&OrgEntry>,
    skipped_count: usize,
    dial: Option<RetrievalDial>,
) -> OrgAnswer {
    let entries: Vec<OrgEntry> = visible.iter().map(|entry| (*entry).clone()).collect();
    let receipt_digest = receipt_digest(&entries, offered_count, skipped_count, dial);
    OrgAnswer {
        visible_count: entries.len(),
        entries,
        offered_count,
        skipped_count,
        dial,
        receipt_digest,
    }
}

/// SHA-256 over the counts, the dial and the visible entries, each field
/// length-prefixed so field boundaries cannot be forged by content. Skipped
/// entries contribute only the skipped count.
fn receipt_digest(
    visible: &[OrgEntry],
    offered_count: usize,
    skipped_count: usize,
    dial: Option<RetrievalDial>,
) -> String {
    let mut hasher = Sha256::new();
    update_field(&mut hasher, "org-brain-answer/v1");
    update_field(&mut hasher, &offered_count.to_string());
    update_field(&mut hasher, &visible.len().to_string());
    update_field(&mut hasher, &skipped_count.to_string());
    update_field(&mut hasher, dial.map_or("none", |dial| dial.as_str()));
    for entry in visible {
        update_field(&mut hasher, &entry.id);
        update_field(&mut hasher, &entry.content);
        update_field(&mut hasher, entry.epistemic_class.as_str());
        update_field(&mut hasher, entry.trust_state.as_str());
        update_field(&mut hasher, &entry.owner);
        update_field(&mut hasher, entry.verifier.as_deref().unwrap_or(""));
        update_field(&mut hasher, &format_opt_i64(entry.verified_at_ms));
        update_field(&mut hasher, &format_opt_i64(entry.expires_at_ms));
        update_field(&mut hasher, &entry.scope.org_id);
        update_field(&mut hasher, entry.scope.team_id.as_deref().unwrap_or(""));
        update_field(&mut hasher, entry.scope.project_id.as_deref().unwrap_or(""));
        update_field(&mut hasher, &entry.evidence_refs.len().to_string());
        for evidence in &entry.evidence_refs {
            update_field(&mut hasher, &evidence.reference);
            update_field(&mut hasher, evidence.digest.as_deref().unwrap_or(""));
        }
    }
    hex_encode(&hasher.finalize())
}

fn update_field(hasher: &mut Sha256, field: &str) {
    hasher.update((field.len() as u64).to_be_bytes());
    hasher.update(field.as_bytes());
}

fn format_opt_i64(value: Option<i64>) -> String {
    value.map_or_else(String::new, |value| value.to_string())
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push_str(&format!("{byte:02x}"));
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn org_scope() -> BrainScopeRef {
        BrainScopeRef::org("org-1")
    }

    fn team_scope() -> BrainScopeRef {
        BrainScopeRef::team("org-1", "team-1")
    }

    fn other_team_scope() -> BrainScopeRef {
        BrainScopeRef::team("org-1", "team-2")
    }

    fn project_scope() -> BrainScopeRef {
        BrainScopeRef::project("org-1", "team-1", "proj-1")
    }

    fn other_project_scope() -> BrainScopeRef {
        BrainScopeRef::project("org-1", "team-1", "proj-2")
    }

    fn entry(id: &str, scope: BrainScopeRef, trust_state: TrustState) -> OrgEntry {
        let verified = trust_state.is_verified();
        OrgEntry {
            id: id.to_string(),
            content: format!("content-{id}"),
            epistemic_class: EpistemicClass::Derived,
            trust_state,
            owner: "owner-1".to_string(),
            verifier: verified.then(|| "verifier-1".to_string()),
            verified_at_ms: verified.then_some(100),
            expires_at_ms: None,
            evidence_refs: vec![EvidenceRef::new(format!("vault:{id}"))],
            scope,
        }
    }

    fn ids<'a>(entries: &[&'a OrgEntry]) -> Vec<&'a str> {
        entries.iter().map(|entry| entry.id.as_str()).collect()
    }

    fn viewer(grants: Vec<BrainScopeRef>, deny_rules: Vec<DenyRule>) -> Viewer {
        Viewer::new(
            "viewer-1",
            grants.into_iter().map(ViewerGrant::from).collect(),
            deny_rules,
        )
    }

    #[test]
    fn org_grant_admits_org_team_and_project_entries_in_same_org() {
        let entries = vec![
            entry("org-fact", org_scope(), TrustState::Verified),
            entry("team-fact", team_scope(), TrustState::Verified),
            entry("project-fact", project_scope(), TrustState::Unverified),
        ];
        let (visible, skipped) = trim_for_viewer(&entries, &[ViewerGrant::from(org_scope())], &[]);
        assert_eq!(ids(&visible), ["org-fact", "team-fact", "project-fact"]);
        assert_eq!(skipped, 0);
    }

    #[test]
    fn team_grant_admits_own_team_and_project_only() {
        let entries = vec![
            entry("org-fact", org_scope(), TrustState::Verified),
            entry("team-fact", team_scope(), TrustState::Verified),
            entry("own-project", project_scope(), TrustState::Verified),
            entry("other-team", other_team_scope(), TrustState::Verified),
        ];
        let (visible, skipped) = trim_for_viewer(&entries, &[ViewerGrant::from(team_scope())], &[]);
        assert_eq!(ids(&visible), ["team-fact", "own-project"]);
        assert_eq!(skipped, 2);
    }

    #[test]
    fn project_grant_admits_only_that_project() {
        let entries = vec![
            entry("org-fact", org_scope(), TrustState::Verified),
            entry("team-fact", team_scope(), TrustState::Verified),
            entry("own-project", project_scope(), TrustState::Verified),
            entry("other-project", other_project_scope(), TrustState::Verified),
        ];
        let grants = [ViewerGrant::from(project_scope())];
        let (visible, skipped) = trim_for_viewer(&entries, &grants, &[]);
        assert_eq!(ids(&visible), ["own-project"]);
        assert_eq!(skipped, 3);
    }

    #[test]
    fn no_grant_and_cross_org_grant_fail_closed() {
        let entries = vec![entry("fact", org_scope(), TrustState::Verified)];
        let (visible, skipped) = trim_for_viewer(&entries, &[], &[]);
        assert!(visible.is_empty());
        assert_eq!(skipped, 1);

        let cross_org = BrainScopeRef::org("org-2");
        let (visible, skipped) = trim_for_viewer(&entries, &[ViewerGrant::from(cross_org)], &[]);
        assert!(visible.is_empty());
        assert_eq!(skipped, 1);
    }

    #[test]
    fn deny_wins_over_org_allow_at_project_scope() {
        let entries = vec![
            entry("org-fact", org_scope(), TrustState::Verified),
            entry("team-fact", team_scope(), TrustState::Verified),
            entry("project-fact", project_scope(), TrustState::Verified),
        ];
        let deny = vec![DenyRule::new(project_scope())];
        let (visible, skipped) =
            trim_for_viewer(&entries, &[ViewerGrant::from(org_scope())], &deny);
        assert_eq!(ids(&visible), ["org-fact", "team-fact"]);
        assert_eq!(skipped, 1);
    }

    #[test]
    fn team_deny_covers_project_entries_in_that_team() {
        let entries = vec![
            entry("org-fact", org_scope(), TrustState::Verified),
            entry("team-fact", team_scope(), TrustState::Verified),
            entry("project-fact", project_scope(), TrustState::Verified),
            entry("other-team-fact", other_team_scope(), TrustState::Verified),
        ];
        let deny = vec![DenyRule::new(team_scope())];
        let (visible, skipped) =
            trim_for_viewer(&entries, &[ViewerGrant::from(org_scope())], &deny);
        assert_eq!(ids(&visible), ["org-fact", "other-team-fact"]);
        assert_eq!(skipped, 2);
    }

    #[test]
    fn entry_specific_deny_blocks_only_that_entry() {
        let entries = vec![
            entry("keep", org_scope(), TrustState::Verified),
            entry("drop", org_scope(), TrustState::Verified),
        ];
        let deny = vec![DenyRule::for_entry(org_scope(), "drop")];
        let (visible, skipped) =
            trim_for_viewer(&entries, &[ViewerGrant::from(org_scope())], &deny);
        assert_eq!(ids(&visible), ["keep"]);
        assert_eq!(skipped, 1);
    }

    #[test]
    fn answer_accounting_holds_and_skipped_entries_are_absent() {
        let entries = vec![
            entry("keep", org_scope(), TrustState::Verified),
            entry("drop", project_scope(), TrustState::Verified),
        ];
        let viewer = viewer(vec![org_scope()], vec![DenyRule::new(project_scope())]);
        let answer = answer_with_receipts(&entries, &viewer);
        assert_eq!(answer.offered_count, 2);
        assert_eq!(answer.visible_count, 1);
        assert_eq!(answer.skipped_count, 1);
        assert!(answer.accounting_holds());
        assert_eq!(answer.entries[0].id, "keep");
        assert!(
            answer
                .entries
                .iter()
                .all(|entry| entry.id != "drop" && entry.content != "content-drop"),
            "withheld entry must not appear in the answer body"
        );
    }

    #[test]
    fn receipt_digest_ignores_withheld_identity_but_tracks_visible_content() {
        let viewer = viewer(vec![org_scope()], vec![DenyRule::new(project_scope())]);
        let first = vec![
            entry("keep", org_scope(), TrustState::Verified),
            entry("drop-a", project_scope(), TrustState::Verified),
        ];
        let renamed_withheld = vec![
            entry("keep", org_scope(), TrustState::Verified),
            entry("drop-b", project_scope(), TrustState::Verified),
        ];
        assert_eq!(
            answer_with_receipts(&first, &viewer).receipt_digest,
            answer_with_receipts(&renamed_withheld, &viewer).receipt_digest,
            "renaming a withheld entry changes only the skipped count, not the digest"
        );

        let mut changed_visible = first.clone();
        changed_visible[0].content = "content-changed".to_string();
        assert_ne!(
            answer_with_receipts(&first, &viewer).receipt_digest,
            answer_with_receipts(&changed_visible, &viewer).receipt_digest,
            "changing visible content must change the digest"
        );
    }

    #[test]
    fn answer_with_no_grants_is_empty_but_fully_accounted() {
        let entries = vec![
            entry("a", org_scope(), TrustState::Verified),
            entry("b", team_scope(), TrustState::Unverified),
        ];
        let answer = answer_with_receipts(&entries, &viewer(vec![], vec![]));
        assert!(answer.entries.is_empty());
        assert_eq!(answer.offered_count, 2);
        assert_eq!(answer.visible_count, 0);
        assert_eq!(answer.skipped_count, 2);
        assert!(answer.accounting_holds());
        assert_eq!(answer.dial, None);
    }

    #[test]
    fn empty_offer_trims_to_empty_answer() {
        let (visible, skipped) = trim_for_viewer(&[], &[ViewerGrant::from(org_scope())], &[]);
        assert!(visible.is_empty());
        assert_eq!(skipped, 0);

        let answer = answer_with_receipts(&[], &viewer(vec![org_scope()], vec![]));
        assert_eq!(answer.offered_count, 0);
        assert!(answer.accounting_holds());
    }

    #[test]
    fn dials_filter_by_trust_after_trim_and_keep_accounting() {
        let entries = vec![
            entry("verified", org_scope(), TrustState::Verified),
            entry("unverified", org_scope(), TrustState::Unverified),
            entry("never", org_scope(), TrustState::NeverReviewed),
        ];
        let viewer = viewer(vec![org_scope()], vec![]);

        let default_question = OrgQuestion::new("what do we know?");
        assert_eq!(default_question.dial, RetrievalDial::VerifiedAndUnreviewed);
        let default_answer = answer_question(&default_question, &entries, &viewer);
        assert_eq!(default_answer.entries.len(), 2);
        assert_eq!(default_answer.skipped_count, 1);
        assert!(default_answer.accounting_holds());
        assert_eq!(
            default_answer.dial,
            Some(RetrievalDial::VerifiedAndUnreviewed)
        );

        let verified_only = answer_question(
            &OrgQuestion::with_dial("q", RetrievalDial::VerifiedOnly),
            &entries,
            &viewer,
        );
        assert_eq!(verified_only.entries.len(), 1);
        assert_eq!(verified_only.entries[0].id, "verified");
        assert_eq!(verified_only.skipped_count, 2);
        assert!(verified_only.accounting_holds());

        let all = answer_question(
            &OrgQuestion::with_dial("q", RetrievalDial::All),
            &entries,
            &viewer,
        );
        assert_eq!(all.entries.len(), 3);
        assert_eq!(all.skipped_count, 0);
        assert!(all.accounting_holds());
    }

    #[test]
    fn expiry_is_carried_and_evaluated_by_caller_not_trimmed() {
        let mut expiring = entry("expiring", org_scope(), TrustState::Verified);
        expiring.expires_at_ms = Some(500);
        assert!(expiring.is_expired_at(500));
        assert!(!expiring.is_expired_at(499));

        let entries = vec![expiring];
        let (visible, skipped) = trim_for_viewer(&entries, &[ViewerGrant::from(org_scope())], &[]);
        assert_eq!(visible.len(), 1, "trim demotes nothing and deletes nothing");
        assert_eq!(skipped, 0);

        let never_expiring = entry("forever", org_scope(), TrustState::Verified);
        assert!(!never_expiring.is_expired_at(i64::MAX));
    }

    #[test]
    fn wire_labels_match_the_spec_vocabulary() {
        assert_eq!(
            serde_json::to_string(&EpistemicClass::Declared).unwrap(),
            "\"declared\""
        );
        assert_eq!(
            serde_json::to_string(&EpistemicClass::Derived).unwrap(),
            "\"derived\""
        );
        assert_eq!(
            serde_json::to_string(&EpistemicClass::Decided).unwrap(),
            "\"decided\""
        );
        assert_eq!(
            serde_json::to_string(&TrustState::Verified).unwrap(),
            "\"verified\""
        );
        assert_eq!(
            serde_json::to_string(&TrustState::Unverified).unwrap(),
            "\"unverified\""
        );
        assert_eq!(
            serde_json::to_string(&TrustState::NeverReviewed).unwrap(),
            "\"never_reviewed\""
        );

        let original = entry("fact", team_scope(), TrustState::Unverified);
        let decoded: OrgEntry =
            serde_json::from_str(&serde_json::to_string(&original).unwrap()).unwrap();
        assert_eq!(decoded, original);
    }
}
