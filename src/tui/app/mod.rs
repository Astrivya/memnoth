//! Session state and the line parser — the pure half of the TUI.
//!
//! Nothing here touches a terminal, which is what makes it testable: the parser
//! turns one typed line into the same [`Verb`] the CLI exposes, the transcript
//! wraps and scrolls deterministically, and only [`crate::tui`] knows what a
//! `Frame` is.
//!
//! The parser is deliberately small. It is not a shell: it splits on
//! whitespace, understands `--flag value` / `--flag=value`, and refuses
//! everything else by name. A line that does not parse becomes an error entry in
//! the transcript, never a panic and never a silent no-op.
use crate::cli::{
    ActionArgs, ActionCommand, ActionInitArgs, AgentListArgs, AgentResultArgs, AgentRunArgs,
    AgentUnpackArgs, AgentsArgs, AgentsCommand, AskArgs, AuditArgs, AuditCommand, AuditExportArgs,
    AuditShowArgs, AuditVerifyArgs, AuthArgs, AuthCommand, AuthLoginArgs, AuthLogoutArgs,
    AuthStatusArgs, AutomationArgs, AutomationCommand, BatchCmdArgs, BillingCommand,
    BillingCommands, BillingInvoicesArgs, BillingLimitsArgs, BillingPlanArgs, BtwArgs, CdArgs,
    CheckpointArgs, CiArgs, CiCommand, CiDetectArgs, CiIndexArgs, CloudArgs, CloudCommand,
    CompactArgs, CompletionArgs, CompletionCommand, CompletionInstallArgs, CompletionShowArgs,
    CompletionUninstallArgs, ConfigArgs, ConfigCommand, ConfigEditArgs, ConfigExplainArgs,
    ConfigGetArgs, ConfigListArgs, ConfigSetArgs, ContextArgs, ContextCommand, CreditsArgs,
    DelegateArgs, DocsArgs, DoctorArgs, DriftArgs, ExportArgs, ExternalImportAction,
    ExternalImportArgs, ExternalImportOptions, GoalArgs, HandoffTopArgs, HookArgs, HookCommand,
    HookInstallArgs, ImpactArgs, ImportArgs, ImportSourceCommand, InstallArgs, KeymapArgs,
    KeysArgs, KeysCommand, KeysListArgs, KeysRevokeAllArgs, KeysRevokeArgs, KgArgs, KgCommand,
    LineageArgs, McpArgs, McpCommand, MergeArgs, OpenArgs, OrgAddMemberArgs, OrgArgs, OrgAuditArgs,
    OrgCommand, OrgDpaClauseArgs, OrgExtensionInstallArgs, OrgExtensionUninstallArgs,
    OrgInvitesArgs, OrgIpClauseArgs, OrgMembersArgs, OrgNamespaceAction, OrgNamespaceArgs,
    OrgOrgsArgs, OrgRemoveMemberArgs, OrgRenameArgs, OrgSetRoleArgs, OrgShowArgs, OrgSsoArgs,
    OrgSwitchArgs, OrgWithdrawArgs, ParallelArgs, PlanArgs, PrivacyArgs, PrivacyCommand,
    PrivacyModeArgs, PrivacyOffArgs, PrivacyOnArgs, PrivacyShowDataArgs, PrivacyStatusArgs,
    ProfileArgs, ProfileCommand, ProfileSetArgs, ProfileShowArgs, ProjectsAccessArgs,
    ProjectsAccessCommand, ProjectsAccessGrantArgs, ProjectsAccessListArgs,
    ProjectsAccessRevokeArgs, ProjectsArgs, ProjectsCommand, ProjectsCreateArgs,
    ProjectsDeleteArgs, ProjectsFileArgs, ProjectsListArgs, ProjectsRenameArgs,
    ProjectsSetVisibilityArgs, ProjectsUnassignedArgs, ProjectsUseArgs, PwdArgs, ReceiptArgs,
    ReceiptCommand, ReceiptShowArgs, ReceiptVerifyArgs, ReceiptWriteArgs, RenameArgs, SchemaArgs,
    ServeArgs, SessionArgs, SessionCommand, SetupArgs, SimulateArgs, SkillAddArgs, SkillArgs,
    SkillCommand, SkillEditArgs, SkillListArgs, SkillRemoveArgs, SkillRunArgs, StatusArgs,
    SyncArgs, TeamAuditArgs, TeamClaimArgs, TeamHandoffArgs, TeamInboxArgs, TeamLockArgs,
    TeamPresenceArgs, TeamReleaseArgs, TeamReviewArgs, TeamTasksArgs, TeamsAddMemberArgs,
    TeamsArgs, TeamsCommand, TeamsCreateArgs, TeamsDeleteArgs, TeamsDisputedArgs, TeamsEnforceArgs,
    TeamsImportExportArgs, TeamsJoinArgs, TeamsListArgs, TeamsMembersArgs, TeamsNamespaceArgs,
    TeamsProvenanceArgs, TeamsRemoveMemberArgs, TeamsRenameArgs, TelemetryArgs, TelemetryCommand,
    TelemetryOffArgs, TelemetryOnArgs, TelemetryStatusArgs, UninstallArgs, VaultArgs, VaultCommand,
    Verb, VersionArgs, WatchArgs, WhoamiArgs, WhyArgs, WorktreeArgs, WorktreeCleanArgs,
    WorktreeCommand, WorktreeCreateArgs, WorktreeDiffArgs, WorktreeListArgs,
};
use crate::tui::jobs::{JobStatus, Jobs};
use crate::tui::panes::{DiffPane, TasksPane, TranscriptPane};
use memnoth_sandbox::rules::RuleDecision;
use memnoth_session::{Role, Session};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use walkdir::WalkDir;
include!("input_1.rs");
include!("input_2.rs");
include!("render_1.rs");
include!("render_2.rs");
include!("session_1.rs");
include!("session_2.rs");
include!("session_3.rs");
include!("state.rs");
// The /org page lists the same verbs as controls; adding one without a row
// fails the directory-actions coverage test.

/// `/org` — the tenant, its roster and its invites, from inside the session.
#[cfg(test)]
mod tests;
#[cfg(test)]
mod update_parse_tests;

include!("core.rs");
include!("followups.rs");
include!("layout.rs");
include!("parse_1.rs");
include!("parse_2.rs");
include!("parse_3.rs");
include!("parse_4.rs");
include!("types_1.rs");
include!("types_2.rs");
