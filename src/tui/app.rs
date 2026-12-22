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
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use crate::cli::{
    ActionArgs, ActionCommand, ActionInitArgs, AgentListArgs, AgentResultArgs, AgentRunArgs,
    AgentUnpackArgs, AgentsArgs, AgentsCommand, AskArgs, AuditArgs, AuditCommand, AuditExportArgs,
    AuditShowArgs, AuditVerifyArgs, AuthArgs, AuthCommand, AuthLoginArgs, AuthLogoutArgs,
    AuthStatusArgs, AutomationArgs, AutomationCommand, BatchCmdArgs, BillingCommand,
    BillingCommands, BillingInvoicesArgs, BillingLimitsArgs, BillingPlanArgs, BtwArgs, CdArgs,
    CheckpointArgs, CiArgs, CiCommand, CiDetectArgs, CiIndexArgs, CloudArgs, CloudCommand,
    CompactArgs, CompletionArgs, CompletionCommand, CompletionInstallArgs, CompletionShowArgs,
    CompletionUninstallArgs, ConfigArgs, ConfigCommand, ConfigEditArgs, ConfigExplainArgs,
    ConfigGetArgs, ConfigListArgs, ConfigSetArgs, CreditsArgs, DelegateArgs, DocsArgs, DoctorArgs,
    DriftArgs, ExportArgs, ExternalImportAction, ExternalImportArgs, ExternalImportOptions,
    GoalArgs, HandoffTopArgs, HookArgs, HookCommand, HookInstallArgs, ImpactArgs, ImportArgs,
    ImportSourceCommand, InstallArgs, KeymapArgs, KeysArgs, KeysCommand, KeysListArgs,
    KeysRevokeAllArgs, KeysRevokeArgs, KgArgs, KgCommand, LineageArgs, McpArgs, McpCommand,
    MergeArgs, OpenArgs, OrgAddMemberArgs, OrgArgs, OrgAuditArgs, OrgCommand, OrgDpaClauseArgs,
    OrgExtensionInstallArgs, OrgExtensionUninstallArgs, OrgInvitesArgs, OrgIpClauseArgs,
    OrgMembersArgs, OrgNamespaceAction, OrgNamespaceArgs, OrgOrgsArgs, OrgRemoveMemberArgs,
    OrgRenameArgs, OrgSetRoleArgs, OrgShowArgs, OrgSsoArgs, OrgSwitchArgs, OrgWithdrawArgs,
    ParallelArgs, PlanArgs, PrivacyArgs, PrivacyCommand, PrivacyModeArgs, PrivacyOffArgs,
    PrivacyOnArgs, PrivacyShowDataArgs, PrivacyStatusArgs, ProfileArgs, ProfileCommand,
    ProfileSetArgs, ProfileShowArgs, ProjectsAccessArgs, ProjectsAccessCommand,
    ProjectsAccessGrantArgs, ProjectsAccessListArgs, ProjectsAccessRevokeArgs, ProjectsArgs,
    ProjectsCommand, ProjectsCreateArgs, ProjectsDeleteArgs, ProjectsFileArgs, ProjectsListArgs,
    ProjectsRenameArgs, ProjectsSetVisibilityArgs, ProjectsUnassignedArgs, ProjectsUseArgs,
    PwdArgs, ReceiptArgs, ReceiptCommand, ReceiptShowArgs, ReceiptVerifyArgs, ReceiptWriteArgs,
    RenameArgs, SchemaArgs, ServeArgs, SessionArgs, SessionCommand, SetupArgs, SimulateArgs,
    SkillAddArgs, SkillArgs, SkillCommand, SkillEditArgs, SkillListArgs, SkillRemoveArgs,
    SkillRunArgs, StatusArgs, SyncArgs, TeamAuditArgs, TeamClaimArgs, TeamHandoffArgs,
    TeamInboxArgs, TeamLockArgs, TeamPresenceArgs, TeamReleaseArgs, TeamReviewArgs, TeamTasksArgs,
    TeamsAddMemberArgs, TeamsArgs, TeamsCommand, TeamsCreateArgs, TeamsDeleteArgs,
    TeamsDisputedArgs, TeamsEnforceArgs, TeamsImportExportArgs, TeamsJoinArgs, TeamsListArgs,
    TeamsMembersArgs, TeamsNamespaceArgs, TeamsProvenanceArgs, TeamsRemoveMemberArgs,
    TeamsRenameArgs, TelemetryArgs, TelemetryCommand, TelemetryOffArgs, TelemetryOnArgs,
    TelemetryStatusArgs, UninstallArgs, VaultArgs, VaultCommand, Verb, VersionArgs, WatchArgs,
    WhoamiArgs, WhyArgs, WorktreeArgs, WorktreeCleanArgs, WorktreeCommand, WorktreeCreateArgs,
    WorktreeDiffArgs, WorktreeListArgs,
};
use crate::tui::jobs::{JobStatus, Jobs};
use crate::tui::panes::{DiffPane, TasksPane, TranscriptPane};
use memnoth_sandbox::rules::RuleDecision;
use memnoth_session::{Role, Session};
use serde_json::Value;
use walkdir::WalkDir;

/// Theme variants for accessibility
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    #[default]
    Default,
    HighContrast,
    NoColor,
}

/// Screen reader mode for accessibility
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScreenReaderMode {
    #[default]
    Off,
    Plain, // Plain text output for mn ask
}

/// How much of the model's reasoning the transcript shows.
///
/// `Auto` is the temporal rule the field has settled on: the block is worth
/// screen space while it is happening, and noise once the answer exists. The
/// other two are the honest extremes, and both are persisted, because a display
/// preference that resets every launch is not a preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThinkingView {
    /// Tail while it streams; one header once the answer starts.
    #[default]
    Auto,
    /// The body stays under the header, in the same fixed three-line tail.
    Always,
    /// The header alone, until the person opens it with `ctrl-r` or a click.
    Never,
}

impl ThinkingView {
    /// The spelling `[ui] thinking` and `/thinking` accept.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Always => "always",
            Self::Never => "never",
        }
    }

    /// Parse a display mode, naming the valid set on a miss.
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "auto" => Ok(Self::Auto),
            "always" | "show" => Ok(Self::Always),
            "never" | "hide" => Ok(Self::Never),
            other => Err(format!(
                "unknown thinking display `{other}`; use auto, always or never"
            )),
        }
    }

    /// The next mode, for a bare `/thinking`.
    pub fn cycle(self) -> Self {
        match self {
            Self::Auto => Self::Always,
            Self::Always => Self::Never,
            Self::Never => Self::Auto,
        }
    }

    /// The sentence the confirmation row prints: what the mode actually does,
    /// not its name twice.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto — tail while it streams, one row once the answer starts",
            Self::Always => "always — the reasoning stays under its header",
            Self::Never => "never — the header alone, unless you open it",
        }
    }
}

/// How much transcript detail the default screen carries.
///
/// `Calm` is the Ledger: one Thinking and one Work summary per turn, opened on
/// demand. `Focus` collapses the turn to one line of activity and leaves the
/// answer in front. `Verbose` starts every group open for debugging a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailMode {
    #[default]
    Calm,
    Focus,
    Verbose,
}

impl DetailMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Calm => "calm",
            Self::Focus => "focus",
            Self::Verbose => "verbose",
        }
    }

    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "calm" | "normal" | "ledger" => Ok(Self::Calm),
            "focus" | "wire" | "minimal" => Ok(Self::Focus),
            "verbose" | "detailed" | "debug" => Ok(Self::Verbose),
            other => Err(format!(
                "unknown detail mode `{other}`; use calm, focus or verbose"
            )),
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            Self::Calm => Self::Focus,
            Self::Focus => Self::Verbose,
            Self::Verbose => Self::Calm,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Calm => "calm — one Thinking and Work summary per turn, opened on demand",
            Self::Focus => "focus — one activity line per turn; details on demand",
            Self::Verbose => "verbose — every group starts open",
        }
    }
}

impl Theme {
    /// The spelling `mn set-theme` and `[ui] theme` accept, and the one saved.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::HighContrast => "high-contrast",
            Self::NoColor => "no-color",
        }
    }

    /// Parse a theme name, naming the valid set on a miss.
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "default" => Ok(Self::Default),
            "high-contrast" | "highcontrast" => Ok(Self::HighContrast),
            "no-color" | "nocolor" => Ok(Self::NoColor),
            other => Err(format!(
                "unknown theme `{other}`; use default, high-contrast or no-color"
            )),
        }
    }
}

impl ScreenReaderMode {
    /// The spelling `mn set-screen-reader` and `[ui] screen_reader` accept.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Plain => "plain",
        }
    }

    /// Parse a screen-reader mode, naming the valid set on a miss.
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "off" => Ok(Self::Off),
            "plain" => Ok(Self::Plain),
            other => Err(format!(
                "unknown screen reader mode `{other}`; use off or plain"
            )),
        }
    }
}

/// Fuzzy path completion state for @file references.
#[derive(Debug, Default)]
pub struct CompletionState {
    /// The @file prefix being completed (e.g., "@src/").
    pub prefix: String,
    /// Matched paths for the current prefix.
    pub matches: Vec<PathBuf>,
    /// Index of the currently selected match.
    pub index: usize,
    /// Whether completion is active (Tab was pressed).
    pub active: bool,
    /// Cursor position when completion started.
    pub cursor_at_start: usize,
    /// Workspace root for finding matches.
    pub workspace_root: PathBuf,
}

/// Which family a mention row belongs to.
///
/// The label is drawn literally in the picker (`[skill]`, `[agent]`, `[file]`):
/// it has to survive `NO_COLOR`, where every semantic colour is Reset, so the
/// category is carried by a word rather than by ink alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MentionKind {
    Skill,
    Agent,
    File,
}

impl MentionKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Skill => "skill",
            Self::Agent => "agent",
            Self::File => "file",
        }
    }
}

/// One row of the unified `@` picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionRow {
    pub kind: MentionKind,
    /// The text the row shows, including its `@` prefix.
    pub name: String,
    /// The token inserted on accept. Equal to `name` for real rows.
    pub token: String,
    /// Where the name came from, in plain words. Empty for a bare path.
    pub description: String,
    /// Character indices of the fuzzy-matched letters in `name`.
    pub hits: Vec<usize>,
    /// False for "nothing here" placeholders: they explain an empty category
    /// but cannot be inserted.
    pub enabled: bool,
}

impl MentionRow {
    fn new(kind: MentionKind, name: String, description: String, hits: Vec<usize>) -> Self {
        Self {
            kind,
            token: name.clone(),
            name,
            description,
            hits,
            enabled: true,
        }
    }

    fn empty(kind: MentionKind, message: &str) -> Self {
        Self {
            kind,
            name: message.to_string(),
            token: String::new(),
            description: String::new(),
            hits: Vec::new(),
            enabled: false,
        }
    }
}

/// State of the `@` picker.
///
/// This is derived from the prompt on every edit: there is no separate mode
/// that can disagree with what the line says. `prefix` is the slice from `@` to
/// the cursor, so a mention typed in the middle of a line keeps the words on
/// either side when it is accepted.
#[derive(Debug, Default)]
pub struct MentionState {
    pub active: bool,
    pub prefix: String,
    /// Character index of the `@` that opened the picker.
    pub start: usize,
    /// Character index of the cursor when that prefix was captured.
    pub end: usize,
    pub rows: Vec<MentionRow>,
    pub selected: usize,
    /// The prefix that was just inserted. While the line still starts with it
    /// the picker stays shut, so accepting a mention does not immediately
    /// re-open the list on the mention it just wrote.
    pub suppressed: Option<String>,
    /// Whether Tab has already moved the highlight once.
    pub cycled: bool,
}

impl MentionState {
    pub fn is_open(&self) -> bool {
        self.active && !self.rows.is_empty()
    }

    /// Only real rows are selectable; placeholders explain an empty category.
    pub fn selectable_rows(&self) -> Vec<usize> {
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| row.enabled.then_some(index))
            .collect()
    }

    pub fn selected_index(&self) -> usize {
        let rows = self.selectable_rows();
        if rows.is_empty() {
            return 0;
        }
        rows.iter()
            .copied()
            .find(|index| *index >= self.selected)
            .unwrap_or_else(|| rows[0])
    }

    pub fn select_relative(&mut self, delta: isize) {
        let rows = self.selectable_rows();
        if rows.is_empty() {
            return;
        }
        let at = self.selected_index().min(rows[rows.len() - 1]);
        let position = rows.iter().position(|index| *index == at).unwrap_or(0);
        let next = (position as isize + delta).rem_euclid(rows.len() as isize) as usize;
        self.selected = rows[next];
        self.cycled = true;
    }

    pub fn close(&mut self) {
        self.active = false;
        self.rows.clear();
        self.selected = 0;
        self.cycled = false;
    }
}

/// A shell command (`!cmd`) pending sandbox policy decision.
#[derive(Debug, Clone)]
pub struct PendingShell {
    /// The full command line after `!`.
    pub command: String,
    /// The sandbox policy decision.
    pub decision: RuleDecision,
    /// Whether yes starts a background job (`/tasks run`) rather than running
    /// it in the foreground (`!cmd`). One box, two destinations: a person who
    /// approved a command should not be asked again because it moved to the
    /// rail.
    pub background: bool,
}

/// A destructive verb parked until the person answers in the TUI's own box.
///
/// `output::confirm()` reads stdin and prints to stdout. From inside the
/// alternate screen that paints the question over the composer, which is what
/// `/uninstall` used to do: the prompt appeared inside "Ask Memnoth anything…"
/// and the y/N answer was read by a screen that was not in line mode.
#[derive(Debug)]
pub struct PendingConsent {
    /// The line the person typed, replayed into the transcript on approval.
    pub line: String,
    /// What the box says: what changes, where, and what is kept.
    pub body: String,
    /// The verb that runs on `y`. Parked, not rebuilt: the flags typed are the
    /// flags that execute.
    pub verb: Verb,
}

impl PendingShell {
    /// The text the confirmation box shows: what would run, why it is asking,
    /// and — when the policy flagged it — that it can destroy work. The keys
    /// are spelled out because this box is the only thing on screen.
    pub fn prompt(&self) -> String {
        let (reason, rule, destructive) = match &self.decision {
            RuleDecision::Ask {
                reason,
                rule,
                destructive,
                ..
            } => (reason.as_str(), rule.as_str(), *destructive),
            RuleDecision::Allow { rule } => ("allowed by policy", rule.as_str(), false),
            RuleDecision::Deny { reason, rule } => (reason.as_str(), rule.as_str(), true),
        };
        let mut text = String::new();
        if destructive {
            text.push_str("destructive — this can remove or overwrite work\n\n");
        }
        text.push_str("run this command?\n\n  ");
        text.push_str(&self.command);
        // The reason usually names the rule that fired; printing the id twice
        // ("rule builtin:68: …  [rule: builtin:68]") reads like a defect.
        text.push_str(&format!("\n\n{reason}"));
        if !reason.contains(rule) {
            text.push_str(&format!("  [rule: {rule}]"));
        }
        if self.background {
            text.push_str("\n\nthis starts a background job (/tasks logs to read it)");
        }
        text.push_str("\n\ny run · n or esc cancel");
        text
    }
}

/// Observation kinds `remember` accepts, mirrored from the vault command so a
/// `/vault remember x --decision …` line reads naturally in the TUI.
const OBSERVATION_KINDS: [&str; 5] = ["fact", "decision", "lesson", "gotcha", "correction"];

/// What a typed line means.
///
/// What `/tasks` was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TasksCommand {
    /// No argument: show or hide the rail.
    Show,
    /// `/tasks run <command>`: start a background process.
    Run(String),
    /// `/tasks status`: one line per job.
    Status,
    /// `/tasks logs [id]`: print a job's tail, or the selected job's.
    Logs(Option<String>),
    /// `/tasks cancel <id>`: stop a running job.
    Cancel(String),
}

/// `Verb` deliberately has no `PartialEq` (it is a clap surface, not a value
/// type), so this enum does not derive one either; tests match on the variant
/// they expect.
#[derive(Debug)]
// Boxing `Run` would allocate on every parsed slash line and break the
// direct `Verb::...` patterns the parser and its tests match on; the enum
// is returned once per input line, so the 320-byte move costs nothing
// measurable there.
#[allow(clippy::large_enum_variant)]
pub enum Parsed {
    /// Nothing to do (blank line).
    Empty,
    /// `/new [name]`: a fresh conversation, in this process.
    NewChat(Option<String>),
    /// `/mode [ask|plan|build|debug|review]`: what the next turn is for.
    /// `None` cycles, so one command walks the whole surface.
    Mode(Option<crate::mode::Mode>),
    /// `/autonomy [ask|accept-edits|auto]`: how much runs unasked.
    Autonomy(Option<crate::mode::Autonomy>),
    /// Leave the session.
    Quit,
    /// Open the help overlay (the command list and the keybindings).
    Help,
    /// Clear the transcript, and with it show the brief again.
    Clear,
    /// `/home`: the brief against the existing transcript.
    Home,
    /// `/sessions` (alias `/resume`): the picker — every conversation on disk,
    /// with a title and a preview, and the one you pick opens here.
    Sessions,
    /// `/models` (and its `/model` alias): browse, search, and switch models.
    ModelsOverlay,
    /// `/mcps`: browse recommended MCPs and Memnoth's host registrations.
    McpsOverlay,
    /// `/live`: the Mcps overlay preset to its Live traffic tab.
    LiveOverlay,
    /// `/theme` with no argument: live preview picker for every palette.
    ThemePicker,
    /// `/theme <id>`: apply one palette directly and save it.
    ThemePalette(crate::tui::theme::Palette),
    /// `/thinking [auto|always|never]`: how much reasoning the transcript
    /// shows. `None` cycles, so the bare command is one keystroke.
    Thinking(Option<ThinkingView>),
    /// `/detail [calm|focus|verbose]`: how much turn structure the default
    /// screen carries. `/focus` is the one-word door to `focus`.
    Detail(Option<DetailMode>),
    /// `/dossier [on|off]`: the optional Case File rail.
    Dossier(Option<bool>),
    /// `/tasks`: the background-task rail and the jobs behind it.
    Tasks(TasksCommand),
    /// `/connect`: open provider connections overlay.
    ConnectOverlay,
    /// A real verb, dispatched through [`crate::commands::execute`].
    Run(Verb),
    /// Plain text: a model turn when one is configured, the stores otherwise.
    Ask(Vec<String>),
    /// `/search`: the two stores, even when a model is configured.
    Search(Vec<String>),
    /// `!cmd`: shell passthrough with sandbox policy checking.
    Shell(String),
    /// `/init`: generate AGENTS.md.
    Init,
    /// `/memory <args>`: the vault status lines, as before.
    Memory,
    /// Bare `/memory`: the current-beliefs surface over the live vault.
    MemoryOverlay,
    /// `/feedback`: open feedback overlay.
    FeedbackOverlay,
    /// `/issue` (alias `/bug`): the same card, with the public tracker chosen.
    IssueOverlay,
    /// `/search` with no argument: open the search overlay.
    SearchOverlay,
    /// `/context`: open the context overlay.
    ContextOverlay,
    /// `/usage`: measured provider token and context receipts for this session.
    UsageReport {
        json: bool,
    },
    /// `/stats`: vault, graph and MCP activity on one page.
    StatsOverlay,
    /// `/vault` and `/vault <subject>`: the browse surface, focused on the
    /// subject when one was named. A bare `/vault` is the surface, not a list
    /// of subcommands; `/vault help` is the list.
    VaultOpen {
        subject: Option<String>,
    },
    /// `/diff`: open the diff overlay.
    DiffOverlay,
    /// `/rewind`: open the checkpoint picker.
    RewindOverlay,
    /// `/checkpoints`: the rows `/checkpoint` wrote, and the one to restore.
    CheckpointsOverlay,
    /// `/context-verify [<session>] [--turn N]`: pick a saved conversation and
    /// re-derive its latest settled turn's context receipt; a typed path opens
    /// directly on that report.
    ContextVerifyOverlay {
        path: Option<PathBuf>,
        turn: Option<usize>,
    },
    /// `/exit-ramp [<path>]`: pick a code-index export in the workspace and
    /// show its reconciled receipt; a typed path opens directly on that receipt.
    ExitRampOverlay {
        path: Option<PathBuf>,
    },
    /// The review hub: `/inbox [tab] [json]` and `/dreaming [json]` (the
    /// Drafts tab). `/inbox` opens Memories, `/inbox dreams|drafts [json]`
    /// Drafts, `/inbox consents [json]` Consents. `None` is the bare
    /// command: a usage note on that tab, not fake rows, because every hub
    /// core is stateless. Decisions only ever draft a line.
    ReviewOverlay(crate::tui::overlays::ReviewTab, Option<String>),
    /// `/mission [json]`: running / queued / needs-you lanes. Bare, the
    /// lanes come from the live session roster; with JSON, from the
    /// mission-board core over the supplied items.
    MissionOverlay(Option<String>),
    /// `/audit` with no subcommand: chain status and the tail of the trail.
    AuditOverlay,
    /// `/palette`: the same command list as ctrl-k, opened by name.
    PaletteOverlay,
    /// `/onboarding`: the five-stage tour, replayed with the current state and
    /// without changing the first-run flag.
    Onboarding,
    /// `/commands`: the whole registry, grouped, with no row limit.
    CommandsOverlay,
    /// `/teams members` with no id: the id only exists in another command's
    /// output, so ask for it with the list instead of a uuid to copy.
    TeamsOverlay,
    /// `/org`: read-only overview of the authenticated organization.
    OrganizationOverlay,
    /// `/keys create`: a form, because the secret is shown once and a session
    /// writes every answer to its transcript on disk.
    KeyCreate {
        name: Option<String>,
        scope: Option<String>,
        project: Option<String>,
        expires_in_days: Option<i64>,
        never_expires: bool,
    },
    /// `/org invite`: the same, for the link and the code.
    Invite {
        email: Option<String>,
        role: Option<String>,
    },
    /// A true statement that is not an error: e.g. a long-running server that
    /// belongs in its own terminal. Shown as an info entry, not a failure.
    Info(String),
    /// A registered CLI verb this line could not build even through the
    /// clap fallback (see `cli_fallback_verb`): a required argument is
    /// missing, or the flags are mistyped. It resolves instead of being
    /// `Unknown`, and the honest answer points at a terminal. Distinct
    /// from `Info` so the command projection can tell a documented verb
    /// from one this line could not run.
    TerminalVerb(String),
    /// `/login`: start the cloud device flow on a worker thread.
    Login,
    /// `/logout`: forget this machine's cloud credentials.
    Logout,
    /// `/permissions`: open the permissions overlay.
    PermissionsOverlay,
    /// A line this parser could not read; the message is the transcript entry.
    /// A known command used wrongly: the string is the usage line.
    Usage(String),
    Unknown(String),
}

/// Who a transcript entry is from, which decides its glyph and colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryRole {
    /// What the person typed.
    User,
    /// What a verb answered.
    Answer,
    /// A failure, shown as the failure it is.
    Error,
    /// A note from the session itself (`/help`, `/sessions`).
    Info,
    /// A tool call the turn has started and not finished: a row with a caret.
    Tool,
    /// A tool call whose result landed. The same row, resolved in place.
    ToolDone,
    /// A tool returned an observed error.
    ToolFailed,
    /// The turn ended before a result was observed; success is not implied.
    ToolInterrupted,
    /// The model's reasoning for one turn, collapsed to a header row until
    /// expandable reasoning/tool detail. Never persisted: it is not the answer.
    Thinking,
    /// A child the main agent delegated to: the task it was given, then what
    /// it reported back. Never persisted as a chat message; the run log is the
    /// durable record.
    Agent,
    /// A `/compact` checkpoint: the quiet rule, token totals and the markdown
    /// summary that replaced the working history.
    Compaction,
}

/// The live state of a turn, derived rather than stored so it cannot disagree
/// with the transcript. The status row names this state; the footer no longer
/// has to say "working" and leave the person to guess what is happening.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnPhase {
    Waiting,
    Thinking,
    Streaming,
    RunningTools,
    WaitingForApproval,
}

impl TurnPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Reaching the model",
            Self::Thinking => "Thinking",
            Self::Streaming => "Writing",
            Self::RunningTools => "Running tools",
            Self::WaitingForApproval => "Waiting on you",
        }
    }
}

/// What a home fact is worth: the colour, and whether the eye should go there.
///
/// This is the closed vocabulary of §11 of the design: `missing` and `stale`
/// are the only states that ask for an action; `working` is motion, not a gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HomeState {
    /// Present and usable; drawn as a plain fact.
    #[default]
    Ready,
    /// Present but holding nothing yet. Neutral, never a success: an empty
    /// vault is not a healthy vault, and a green dot there is a lie.
    Empty,
    /// Absent, so `next` carries the command that builds it. Yellow.
    Missing,
    /// Present but behind; yellow, because `suggested` can catch it up.
    Stale,
    /// Work is running for this row right now: the value is a live stage, not a
    /// settled fact. Neutral ink, because motion is the signal.
    Working,
}

/// One label/value row of the brief: `vault   412 beliefs · 18 closed`.
#[derive(Debug, Clone)]
pub struct Fact {
    /// The word in the left column. Fixed width, so the values line up.
    pub label: &'static str,
    /// What is true right now, with units.
    pub value: String,
    /// Whether that truth is a problem.
    pub state: HomeState,
}

/// One row of `next`.
///
/// A step without a command is the invitation to type in the prompt. It is a
/// row in the brief but not an affordance: the cursor skips it, so nothing on
/// screen looks clickable and does nothing when you press enter.
#[derive(Debug, Clone)]
pub struct Step {
    /// The command, as it would be typed, with the slash.
    pub command: String,
    /// One clause about the answer it gives.
    pub description: String,
    /// Whether `enter` has something to run.
    pub runnable: bool,
}

/// One line of team news: what the coordination board recorded, and when.
///
/// It is a fact, not an affordance: the team section reports what happened on
/// the board, and the verbs that act on it stay where commands live.
#[derive(Debug, Clone)]
pub struct TeamUpdate {
    /// Humanised age (`2m ago`). Empty on a hint row.
    pub age: String,
    /// Session the update came from, or `board` for an unclaimed task. Empty
    /// on a hint row.
    pub actor: String,
    /// One line, already stripped of newlines.
    pub text: String,
    /// True while a message nobody has acknowledged.
    pub unread: bool,
    /// The view Enter opens: the inbox for a message, the board for a task,
    /// the command itself on an action row. `None` on a row that is only a
    /// sentence.
    pub command: Option<String>,
    /// When the row happened, as epoch milliseconds. Zero on a hint or action
    /// row; ordering is only meaningful for events.
    pub at: i64,
}

/// The startup screen: what this session opened, what is missing, what to do
/// next — then out of the way.
///
/// It is structured rather than a block of text so the layout can decide what
/// each part looks like: the same values read as a wall of prose in a narrow
/// terminal and as a table when the columns line up.
#[derive(Debug, Clone, Default)]
pub struct Home {
    /// `session "payments" · astrivya`, or empty for the default conversation
    /// on a local machine, which has nothing to add to the masthead.
    pub identity: String,
    /// The fact grid, in reading order: what is here, what is not.
    pub facts: Vec<Fact>,
    /// The shortest path to something useful, most-needed first.
    pub steps: Vec<Step>,
    /// What the board recorded recently, newest first. Drawn as the `team`
    /// section under `status`; a hint row when there is nothing to report.
    pub team: Vec<TeamUpdate>,
    /// The last line of `suggested`: the invitation to type in the prompt, shown only
    /// when a model is configured. It is a row, not an affordance.
    pub invitation: Option<String>,
    /// How many turns the session file behind this brief already holds.
    ///
    /// The brief is drawn over history on every launch, so the count is what
    /// makes `esc` a specific promise — "show those" — instead of a key that
    /// might close the screen.
    pub hidden_turns: usize,
    /// The latest release the background check found, without its leading `v`.
    /// `None` until the check answers, and on every machine already current.
    pub update_available: Option<String>,
}

impl Home {
    /// How many team rows do something. They hold the cursor positions before
    /// `steps`, in reading order.
    pub fn team_actions(&self) -> usize {
        self.team.iter().filter(|row| row.command.is_some()).count()
    }

    /// The team row at cursor position `position`.
    pub fn team_at(&self, position: usize) -> Option<&TeamUpdate> {
        self.team
            .iter()
            .filter(|row| row.command.is_some())
            .nth(position)
    }
}

/// One concrete follow-up prompt offered under a finished answer.
///
/// The label is what the button prints (`[1] verify: rerun cargo test`); the
/// prompt is the exact draft placed in the composer when the button is used.
/// Both are built from the turn's own data and are never persisted: a resumed
/// session reads as the conversation that was had, not as a menu of maybes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowUp {
    /// Short, sanitized label naming a real verb or path from the turn.
    pub label: String,
    /// The exact text copied into the composer as an editable draft.
    pub prompt: String,
    /// Whether choosing this item is itself the answer. A clarification
    /// option is a whole reply, so picking it sends the line; a derived
    /// suggestion is only a draft, so picking it waits for the person's Enter.
    pub submit: bool,
}

/// The facts a finished turn actually produced, used only to derive follow-ups.
///
/// A tool name, a failed call, a write receipt's path — all observed by this
/// turn. Building this costs no network call, writes no file, and carries no
/// privileged payload out of the app.
#[derive(Debug, Default)]
pub struct TurnFacts {
    /// Tool names this turn used, paired with whether that call ended in failure.
    pub tools: Vec<(String, bool)>,
    /// Paths this turn wrote, in the order the receipts recorded them.
    pub writes: Vec<String>,
}

/// Control characters (ANSI escapes included) have no place on a button row.
fn clean_followup_text(raw: &str) -> String {
    raw.chars()
        .filter(|ch| !ch.is_control())
        .take(160)
        .collect::<String>()
        .trim()
        .to_string()
}

fn is_test_tool(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower == "test" || lower == "tests" {
        return true;
    }
    if !lower.contains("test") {
        return false;
    }
    [
        "cargo", "nextest", "npm", "pnpm", "yarn", "pytest", "jest", "vitest", "go test", "gradle",
        "mvn", "rspec", "dotnet",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn short_path(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

fn add_followup(
    out: &mut Vec<FollowUp>,
    seen: &mut std::collections::BTreeSet<String>,
    label: String,
    prompt: String,
) {
    let label = clean_followup_text(&label);
    let prompt = clean_followup_text(&prompt);
    if label.is_empty() || prompt.is_empty() || !seen.insert(label.clone()) {
        return;
    }
    out.push(FollowUp {
        label,
        prompt,
        submit: false,
    });
}

/// The options a clarification question offers, if it offers any.
///
/// The agent is asked to put each option of a multiple-choice question on its
/// own line, ending with `Other`. Models label those lines either as `A) ...`
/// or as `1) ...`; both are read, because the person wants to choose, not to
/// police which list style the model picked. Those lines are the only thing
/// that becomes a selectable answer: an ordinary answer is not a menu, so
/// nothing is offered unless a contiguous run of markers starts at `A` or `1`
/// and there are at least two of them. A closing line after the menu is
/// allowed, because holding the options to the very last line is not worth
/// losing the choice for; a mid-sentence "A) ..." is still not a line and
/// never matches. A question that buried its examples inside a trailing
/// `(e.g., ...)` aside is the one fallback, so an option the answer already
/// printed never has to be retyped.
pub fn clarification_choices(answer: &str) -> Vec<FollowUp> {
    let options = line_choices(answer);
    if options.len() >= 2 {
        return menu(options);
    }
    inline_choices(answer)
}

/// The longest contiguous run of markers that opens a menu.
///
/// A blank row or a closing sentence ends a run but does not erase it: the
/// last complete menu in the message is the one offered.
fn line_choices(answer: &str) -> Vec<(Marker, String)> {
    let mut best: Vec<(Marker, String)> = Vec::new();
    let mut run: Vec<(Marker, String)> = Vec::new();
    for line in answer.lines() {
        let Some((marker, text)) = option_line(line) else {
            if run.len() > best.len() {
                best = std::mem::take(&mut run);
            }
            run.clear();
            continue;
        };
        // A run continues only in order and only in one style: `A) ... 2) ...`
        // is two half-lists, not a menu.
        let continues = match run.last() {
            Some((last, _)) => last.next() == marker,
            None => marker.opens(),
        };
        if !continues {
            if run.len() > best.len() {
                best = std::mem::take(&mut run);
            }
            run.clear();
        }
        if continues || marker.opens() {
            run.push((marker, text));
        }
    }
    if run.len() > best.len() {
        best = run;
    }
    best
}

/// Turn parsed options into rows, and only if there is a plausible menu.
fn menu(options: Vec<(Marker, String)>) -> Vec<FollowUp> {
    if options.len() < 2 || options.len() > 9 {
        return Vec::new();
    }
    options
        .into_iter()
        .map(|(marker, text)| {
            let label = clean_followup_text(&format!("{} {text}", marker.label()));
            if is_custom_answer(&text) {
                // "Other" is the escape hatch: the label stays a choice, but
                // picking it opens an empty draft instead of sending the word.
                FollowUp {
                    label,
                    prompt: "Other: ".to_string(),
                    submit: false,
                }
            } else {
                FollowUp {
                    prompt: format!("{} {text}", marker.label()),
                    label,
                    submit: true,
                }
            }
        })
        .collect()
}

/// The choices an answer prints in prose rather than on their own lines.
///
/// A parenthetical example list is the more explicit shape, so it wins; a
/// comma list inside the question itself is the more common one, so it is
/// read second. Both exist because the person should never have to retype an
/// option the answer already printed.
fn inline_choices(answer: &str) -> Vec<FollowUp> {
    let choices = parenthetical_choices(answer);
    if choices.is_empty() {
        comma_list_choices(answer)
    } else {
        choices
    }
}

/// The options a question listed inside a trailing `(e.g., ...)` aside.
///
/// Not every model puts its menu on separate lines; some ask the question
/// once and print the likely answers in parentheses. When that aside sits in
/// the final line, ends the question, and names at least two items, offering
/// them is strictly better than making the person retype what the answer
/// already says. A single example (`(e.g., under 100ms)`) is just prose and
/// is left alone.
fn parenthetical_choices(answer: &str) -> Vec<FollowUp> {
    let Some(last) = answer.lines().map(str::trim).rfind(|line| !line.is_empty()) else {
        return Vec::new();
    };
    if !last.ends_with('?') {
        return Vec::new();
    }
    let Some(open) = last.rfind('(') else {
        return Vec::new();
    };
    let Some(close) = last[open..].find(')').map(|offset| offset + open) else {
        return Vec::new();
    };
    let aside = last[open + 1..close].trim();
    let lower = aside.to_ascii_lowercase();
    let mut list = None;
    for prefix in [
        "e.g.,",
        "e.g.",
        "for example,",
        "for example",
        "such as",
        "i.e.,",
        "i.e.",
    ] {
        if lower.starts_with(prefix) {
            list = Some(
                aside[prefix.len()..]
                    .trim_start_matches([':', ',', ' '])
                    .trim(),
            );
            break;
        }
    }
    let Some(list) = list else {
        return Vec::new();
    };
    let mut items: Vec<String> = Vec::new();
    for part in list.split([',', ';']) {
        let item = part.trim().trim_end_matches(['.', '…']);
        let item = item
            .strip_prefix("or ")
            .or_else(|| item.strip_prefix("and "))
            .unwrap_or(item)
            .trim();
        if item.is_empty() || item.chars().count() > 80 {
            return Vec::new();
        }
        items.push(item.to_string());
    }
    if items.len() < 2 || items.len() > 9 {
        return Vec::new();
    }
    numbered(items)
}

/// The options a question printed as a comma list in its own sentence.
///
/// Models often ask "Is it for A, B, or C?" — the alternatives are inside the
/// question, not under it. The last question in the answer is the one the
/// person has to answer now, so its closing comma run is read as a menu when
/// it has the `..., or X?` shape and its first item follows a lead-in the
/// question itself names (`for`, `about`, `handle`, `such as`, a colon, …).
/// Without a lead-in the comma run is ordinary prose — "Why does the build
/// fail because of A, B, and C?" is a question with a reason list, not a
/// menu — and nothing is offered.
fn comma_list_choices(answer: &str) -> Vec<FollowUp> {
    let Some(end) = answer.rfind('?') else {
        return Vec::new();
    };
    let before = &answer[..end];
    let start = before
        .rfind(['.', '!', '?'])
        .map(|index| index + 1)
        .unwrap_or(0);
    // The question may be wrapped across several lines; an option list is one
    // sentence, so the line breaks are only wrapping and are collapsed.
    let question = before[start..]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let parts: Vec<&str> = question.split(',').map(str::trim).collect();
    if parts.len() < 2 {
        return Vec::new();
    }
    let last = parts[parts.len() - 1].to_ascii_lowercase();
    if !(last.starts_with("or ") || last.starts_with("and ")) {
        return Vec::new();
    }
    let Some(first) = strip_lead_in(parts[0]) else {
        return Vec::new();
    };
    let mut items = vec![first.to_string()];
    for part in &parts[1..] {
        let item = strip_conjunction(part)
            .trim()
            .trim_end_matches(['.', ',', '…'])
            .trim();
        if item.is_empty() || item.chars().count() > 80 {
            return Vec::new();
        }
        items.push(item.to_string());
    }
    numbered(items)
}

/// The framing words a question uses before its first option.
///
/// "Is it for managing room assignments" has to yield "room assignments", or
/// the first button repeats the question. Only a known lead-in is cut: a
/// question that names none is not a list, so it is left as prose.
fn strip_lead_in(chunk: &str) -> Option<&str> {
    const LEAD_INS: [&str; 26] = [
        "for managing ",
        "for handling ",
        "for tracking ",
        "for supporting ",
        "focus on ",
        "focused on ",
        "for ",
        "about ",
        "among ",
        "between ",
        "such as ",
        "including ",
        "like ",
        "handle ",
        "handles ",
        "support ",
        "supports ",
        "include ",
        "includes ",
        "cover ",
        "covers ",
        "want ",
        "prefer ",
        "choose ",
        "use ",
        "using ",
    ];
    let lower = chunk.to_ascii_lowercase();
    let mut cut = 0;
    for marker in LEAD_INS {
        if let Some(position) = last_word(&lower, marker) {
            cut = cut.max(position + marker.len());
        }
    }
    // "The choices are: A, B, or C" names the list with a colon.
    if let Some(colon) = lower.rfind(':') {
        cut = cut.max(colon + 1);
    }
    if cut == 0 {
        // Nothing framed the first item, so this is a sentence with commas in
        // it, not a list of answers.
        return None;
    }
    let item = chunk[cut..].trim().trim_end_matches(['.', ',', '…']).trim();
    if item.is_empty() || item.chars().count() > 80 {
        return None;
    }
    Some(item)
}

/// The last whole-word occurrence of `needle` in `haystack`.
///
/// The lead-in has to start a word: "because of" contains "use " but does not
/// use anything, and cutting there would turn a reason list into a menu.
fn last_word(haystack: &str, needle: &str) -> Option<usize> {
    let mut from = 0;
    let mut found = None;
    while let Some(offset) = haystack[from..].find(needle) {
        let position = from + offset;
        let starts_word = position == 0
            || !haystack[..position]
                .chars()
                .next_back()
                .is_some_and(|ch| ch.is_alphanumeric());
        if starts_word {
            found = Some(position);
        }
        from = position + needle.len();
    }
    found
}

/// Drop the conjunction a list item may carry (`or all of the above`).
fn strip_conjunction(text: &str) -> &str {
    let lower = text.to_ascii_lowercase();
    for prefix in ["or ", "and "] {
        if lower.starts_with(prefix) {
            return text[prefix.len()..].trim();
        }
    }
    text.trim()
}

/// Number a list of option texts from one.
fn numbered(items: Vec<String>) -> Vec<FollowUp> {
    menu(
        items
            .into_iter()
            .enumerate()
            .map(|(index, text)| (Marker::Number(index as u32 + 1), text))
            .collect(),
    )
}

/// How a menu labels one option: `A)`/`B)` or `1)`/`2)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Marker {
    Letter(char),
    Number(u32),
}

impl Marker {
    /// The marker the next option of this run must carry.
    fn next(self) -> Marker {
        match self {
            Marker::Letter(letter) => Marker::Letter((letter as u8 + 1) as char),
            Marker::Number(number) => Marker::Number(number + 1),
        }
    }

    /// Whether this marker can open a menu.
    fn opens(self) -> bool {
        matches!(self, Marker::Letter('A') | Marker::Number(1))
    }

    /// How the marker prints in a row label and in the reply that is sent.
    fn label(self) -> String {
        match self {
            Marker::Letter(letter) => format!("{letter})"),
            Marker::Number(number) => format!("{number})"),
        }
    }
}

/// Whether an option exists only to let the person write their own answer.
fn is_custom_answer(text: &str) -> bool {
    let lower = text
        .trim()
        .trim_end_matches(['.', ':', '…'])
        .to_ascii_lowercase();
    if lower.contains("your own") {
        return true;
    }
    [
        "other",
        "something else",
        "custom",
        "none of these",
        "none of the above",
    ]
    .iter()
    .any(|needle| {
        lower == *needle
            || lower.starts_with(&format!("{needle} "))
            || lower.starts_with(&format!("{needle}:"))
    })
}

/// Parse one `A) text` or `1) text` line, tolerating the list markers a model
/// puts in front of it (`- `, `* `, `**`, `(1)`) without accepting a sentence
/// that begins with a letter or a number and a bracket.
fn option_line(raw: &str) -> Option<(Marker, String)> {
    let mut line = raw.trim();
    for marker in ["- ", "* ", "• ", "> "] {
        if let Some(rest) = line.strip_prefix(marker) {
            line = rest.trim_start();
            break;
        }
    }
    let line = line.trim_start_matches('*').trim_start();
    let line = line.strip_prefix('(').map(str::trim_start).unwrap_or(line);
    let mut chars = line.chars();
    let first = chars.next()?;
    let (marker, after) = if first.is_ascii_digit() {
        let end = line
            .find(|ch: char| !ch.is_ascii_digit())
            .unwrap_or(line.len());
        let number: u32 = line[..end].parse().ok()?;
        if number == 0 {
            return None;
        }
        (Marker::Number(number), &line[end..])
    } else {
        let letter = first.to_ascii_uppercase();
        if !letter.is_ascii_uppercase() {
            return None;
        }
        (Marker::Letter(letter), chars.as_str())
    };
    let rest = after
        .strip_prefix(')')
        .or_else(|| after.strip_prefix('.'))
        .or_else(|| after.strip_prefix(':'))?
        .trim_start_matches('*');
    // `A)` needs a space after the bracket; `A.` and `A:` are accepted the same
    // way so the parser does not depend on one exact style.
    if !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let text = rest
        .trim()
        .trim_end_matches('*')
        .trim()
        .trim_end_matches(['.', ','])
        .trim()
        .to_string();
    if text.is_empty() || text.chars().count() > 160 {
        return None;
    }
    Some((marker, text))
}

/// At most four follow-ups, derived deterministically from one finished turn.
///
/// A suggestion is an offer, not a promise: every label names a verb or path
/// the turn actually touched and asks the person to decide. What is absent
/// matters as much as what is present — no "tell me more", no re-offering a
/// test that just passed, and no action the turn already completed.
pub fn derive_followups(facts: &TurnFacts) -> Vec<FollowUp> {
    let mut out: Vec<FollowUp> = Vec::new();
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

    // A failed test is the one verification worth offering. Re-running a suite
    // that just passed would invent work the turn already did.
    for (tool, failed) in &facts.tools {
        let tool = clean_followup_text(tool);
        if tool.is_empty() || !*failed || !is_test_tool(&tool) {
            continue;
        }
        add_followup(
            &mut out,
            &mut seen,
            format!("verify: rerun {tool}"),
            format!("Rerun {tool} and report the failing cases."),
        );
        break;
    }

    let mut paths: Vec<String> = Vec::new();
    for raw in &facts.writes {
        let path = clean_followup_text(raw);
        if path.is_empty() || paths.contains(&path) {
            continue;
        }
        paths.push(path);
    }
    for path in paths.iter().take(2) {
        add_followup(
            &mut out,
            &mut seen,
            format!("explain: why {} changed", short_path(path)),
            format!("Explain what changed in {path} and why."),
        );
    }

    if let Some(source) = paths.iter().find(|path| {
        let lower = path.to_ascii_lowercase();
        !lower.contains("test") && !lower.ends_with(".md")
    }) {
        add_followup(
            &mut out,
            &mut seen,
            format!("extend: test {}", short_path(source)),
            format!("Add a test covering the change in {source}."),
        );
    }

    // Land is only an offer when there is something real to stage and the turn
    // did not already commit it.
    let committed = facts
        .tools
        .iter()
        .any(|(name, _)| name.to_ascii_lowercase().contains("commit"));
    if !committed && let Some(path) = paths.first() {
        add_followup(
            &mut out,
            &mut seen,
            format!("commit: stage {}", short_path(path)),
            format!("Stage {path} for commit."),
        );
    }

    out.truncate(4);
    out
}

/// Which turn-level group a summary row belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnGroupKind {
    Thinking,
    Work,
}

/// What a click on a transcript row opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailTarget {
    /// One entry's own detail or case-file card.
    Entry(usize),
    /// All reasoning phases in one turn, keyed by the first thinking entry.
    ThinkingGroup(usize),
    /// All tool calls in one turn, keyed by the first tool entry.
    WorkGroup(usize),
    /// The evidence/receipt footer under an answer, keyed by the answer entry.
    Evidence(usize),
}

/// One drawn transcript row, with the entry it came from when there is one.
///
/// The sixth field is the click target when a summary row opens a turn-level
/// group instead of one entry's own detail.
type VisualLine = (
    EntryRole,
    ratatui::text::Line<'static>,
    bool,
    Option<usize>,
    Option<usize>,
    Option<DetailTarget>,
);

/// Wrapped rows cached across frames: `(fingerprint, width, rows)`.
type VisualCache = std::cell::RefCell<Option<(u64, usize, std::rc::Rc<Vec<VisualLine>>)>>;

/// One unbanded row of air between transcript groups.
fn push_air(out: &mut Vec<VisualLine>) {
    out.push((
        EntryRole::Info,
        ratatui::text::Line::from(""),
        false,
        None,
        None,
        None,
    ));
}

/// The structured payload behind a finished tool row, when the provider's
/// call carried enough to draw a case-file card: what was claimed, where,
/// and what it replaced. Built from the call's own arguments at input
/// time and completed at finish; never reconstructed from the row's label
/// afterwards, and `None` on every entry that is not a finished tool call
/// of a carded kind.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolCard {
    /// `edit_file` with a non-empty `old`: a claim superseding text that
    /// was there. `at_ms` is the entry's own stamp (when the call row
    /// opened), so the provenance row and the layer headers read one
    /// clock. The schema carries no reason field, so neither does the
    /// card: marginalia would be invented, not reported.
    Edit {
        path: String,
        old: String,
        new: String,
        at_ms: i64,
    },
    /// A whole-file write: `write_file`, or `edit_file` with an empty `old`.
    /// `replaced` starts false and is refined at finish when the result says
    /// the file already existed, so the card can name create vs replace
    /// without guessing.
    Write {
        path: String,
        new: String,
        replaced: bool,
    },
    /// `read_file`: an exhibit. One entry per call; consecutive reads are
    /// grouped into one exhibits block at render time. The range is the
    /// 1-based inclusive range the call asked for, when it asked for both
    /// ends.
    Read {
        items: Vec<(String, Option<(u32, u32)>)>,
    },
    /// A shell call (`run_command`, or a `!` line): the command, the last
    /// lines it printed, and how it ended.
    Shell {
        cmd: String,
        tail: String,
        ok: bool,
        secs: Option<f64>,
    },
}

impl ToolCard {
    /// The spine glyph for the card kind: a claim is a diamond, an exhibit
    /// a round marker, a run a pointer. Outcome rides in words beside it.
    pub fn glyph(&self) -> &'static str {
        match self {
            ToolCard::Edit { .. } | ToolCard::Write { .. } => "◆",
            ToolCard::Read { .. } => "●",
            ToolCard::Shell { .. } => "▸",
        }
    }

    /// The file the card is about, when it is about exactly one file.
    pub fn path(&self) -> Option<&str> {
        match self {
            ToolCard::Edit { path, .. } | ToolCard::Write { path, .. } => Some(path),
            ToolCard::Read { items } => items.first().map(|(path, _)| path.as_str()),
            ToolCard::Shell { .. } => None,
        }
    }

    /// Whether the card starts ready to read. Code changes are the point of
    /// the turn, so edits and writes open the whole change; reads stay an
    /// exhibit line, a passing shell run stays folded, and a failed run opens
    /// so its error tail is on screen.
    pub fn default_expanded(&self, failed: bool) -> bool {
        match self {
            ToolCard::Edit { .. } | ToolCard::Write { .. } => true,
            ToolCard::Read { .. } => false,
            ToolCard::Shell { .. } => failed,
        }
    }
}

/// One entry in the transcript. Wrapped lines still belong to one entry.
#[derive(Debug, Clone)]
pub struct Entry {
    /// Who it is from.
    pub role: EntryRole,
    /// The text, possibly multi-line.
    pub text: String,
    /// When the line was produced, in milliseconds since the Unix epoch.
    ///
    /// Recorded at the moment it happened — the turn's own `at_ms` when a
    /// session is resumed, the clock when the line is written. It is never
    /// stamped while drawing: a render-time clock would make every row read as
    /// the moment the screen last repainted, which is a fact about the terminal
    /// rather than about the conversation.
    pub at_ms: i64,
    /// Still streaming: the last visual line carries the caret glyph.
    pub live: bool,
    /// Expanded state for reasoning and correlated tool details.
    pub expanded: bool,
    /// Whether a finished run of tool calls has been unfolded. Kept apart from
    /// `expanded`: the summary opens the individual rows, and only a second
    /// click on a row opens that row's evidence.
    pub group_expanded: bool,
    /// Whether the person explicitly toggled this entry's group. An edit
    /// opens its Work group by default, but that default must not undo a
    /// manual collapse later in the same turn.
    pub group_touched: bool,
    /// Whether a delegated child settled as failed (agent rows only).
    pub agent_failed: bool,
    /// Provider run id of the delegated child this row tracks, so Started,
    /// Progress and Returned resolve the same chat row in place.
    pub agent_run_id: Option<String>,
    /// How long reasoning took, once it settled. `None` for every other role
    /// and for reasoning that is still streaming; the header reads it as
    /// `Thought for 4.2s` instead of inventing a duration.
    pub duration_ms: Option<i64>,
    /// The turn's pace, stamped when the answer settles: `17s · 5.5 tps ·
    /// ↑24k ↓8`. Rendered as one dim line under the answer; never persisted,
    /// because the receipt already carries the same numbers in the file.
    pub stats: Option<String>,
    /// Full per-turn metrics moved out of the footer into the Evidence
    /// overlay: elapsed time, throughput, tool count, token total and belief
    /// writes. Never rendered inline and never persisted.
    pub turn_detail: Option<String>,
    /// Provider call identity, present for event-correlated live tool rows.
    pub tool_call_id: Option<String>,
    /// Sanitized, bounded result detail; hidden until the call row is expanded.
    pub tool_detail: Option<String>,
    /// The provider's tool name, kept after `text` becomes a human label so a
    /// later input delta can re-render the row instead of appending JSON to it.
    pub tool_name: Option<String>,
    /// The case-file card payload, begun when the call's arguments arrive
    /// and completed when its outcome lands. Rendered only on a finished
    /// tool row (`ToolDone`/`ToolFailed`) with `[ui] tool_cards` on;
    /// `None` keeps today's plain-text row.
    pub card: Option<ToolCard>,
    /// Concrete follow-up prompts for a finished answer, rendered directly
    /// under it. Empty for every other role and for streaming/live answers.
    /// Never persisted: they belong to this screen, not to the session file.
    pub follow_ups: Vec<FollowUp>,
}

/// Clock label for a settled turn: `0.0s`, `46s`, or `1m 30s`.
fn turn_elapsed(elapsed_ms: i64) -> String {
    let elapsed = elapsed_ms.max(0) as f64 / 1000.0;
    if elapsed < 10.0 {
        format!("{elapsed:.1}s")
    } else if elapsed < 60.0 {
        format!("{}s", elapsed.round() as u64)
    } else {
        format!(
            "{}m {:02}s",
            (elapsed / 60.0) as u64,
            (elapsed % 60.0) as u64
        )
    }
}

/// Compact footer under a settled answer: elapsed time, tool count, token
/// total and the one Evidence affordance. Returns `None` for a plain reply
/// with no tools, so trivial chat answers carry no footer at all; a reply cut
/// at the token limit always keeps its warning visible.
pub fn turn_stats(
    elapsed_ms: i64,
    tools: usize,
    total_tokens: u64,
    truncated: bool,
) -> Option<String> {
    if tools == 0 && !truncated {
        return None;
    }
    let mut parts = vec![turn_elapsed(elapsed_ms)];
    if tools > 0 {
        parts.push(format!(
            "{tools} {}",
            if tools == 1 { "tool" } else { "tools" }
        ));
    }
    if total_tokens > 0 {
        parts.push(format!("{} tok", compact_tokens(total_tokens)));
    }
    if truncated {
        parts.push("cut at token limit".to_string());
    }
    parts.push("evidence ▸".to_string());
    Some(parts.join(" · "))
}

/// Full per-turn metrics shown in the Evidence overlay rather than the
/// transcript footer: elapsed time, throughput, tools, tokens and belief
/// writes.
pub fn turn_detail(
    elapsed_ms: i64,
    output: u64,
    tools: usize,
    total_tokens: u64,
    beliefs: usize,
) -> String {
    let elapsed = elapsed_ms.max(0) as f64 / 1000.0;
    let mut parts = vec![turn_elapsed(elapsed_ms)];
    if output > 0 && elapsed > 0.0 {
        let rate = output as f64 / elapsed;
        parts.push(format!("{} tok/s", rate.round() as u64));
    }
    if tools > 0 {
        parts.push(format!(
            "{tools} {}",
            if tools == 1 { "tool" } else { "tools" }
        ));
    }
    if total_tokens > 0 {
        parts.push(format!("{} tokens", compact_tokens(total_tokens)));
    }
    if beliefs > 0 {
        parts.push(format!(
            "+{beliefs} {}",
            if beliefs == 1 { "belief" } else { "beliefs" }
        ));
    }
    parts.join(" · ")
}
fn char_index_to_byte(input: &str, index: usize) -> usize {
    input
        .char_indices()
        .nth(index)
        .map(|(byte, _)| byte)
        .unwrap_or(input.len())
}

/// How close in time two presses on one cell must be to count as a double
/// click: 500 ms, the default most desktops use.
const DOUBLE_CLICK_MS: i64 = 500;

/// The character range of the whitespace-delimited word under `index`, in
/// character indices `(start, end)` with `end` exclusive.
///
/// A press on letters selects the word they belong to; a press on spaces
/// selects the run of spaces, which is what a double click between two words
/// does in a text editor. An index at the end of the draft selects the last
/// word (or the spaces after it). Empty input yields an empty range.
fn word_bounds(input: &str, index: usize) -> (usize, usize) {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let at = index.min(len);
    let on_word = |c: char| !c.is_whitespace();
    let inside_word = chars.get(at).is_some_and(|c| on_word(*c))
        || (at == len && at > 0 && on_word(chars[at - 1]));
    let wanted = |c: char| on_word(c) == inside_word;
    let mut start = at;
    while start > 0 && wanted(chars[start - 1]) {
        start -= 1;
    }
    let mut end = at;
    while end < len && wanted(chars[end]) {
        end += 1;
    }
    (start, end)
}

fn word_left_index(input: &str, cursor: usize) -> usize {
    let chars: Vec<char> = input.chars().collect();
    let mut index = cursor.min(chars.len());
    while index > 0 && chars[index - 1].is_whitespace() {
        index -= 1;
    }
    while index > 0 && !chars[index - 1].is_whitespace() {
        index -= 1;
    }
    index
}

fn word_right_index(input: &str, cursor: usize) -> usize {
    let chars: Vec<char> = input.chars().collect();
    let mut index = cursor.min(chars.len());
    while index < chars.len() && chars[index].is_whitespace() {
        index += 1;
    }
    while index < chars.len() && !chars[index].is_whitespace() {
        index += 1;
    }
    index
}

/// `input` split into hard-wrapped rows like the footer draws it, paired with
/// each row's starting character index in the input.
pub(crate) fn composer_rows(input: &str, usable: usize) -> Vec<(usize, String)> {
    let usable = usable.max(1);
    let mut rows = vec![(0usize, String::new())];
    let mut col = 0usize;
    let mut index = 0usize;
    for ch in input.chars() {
        if ch == '\n' {
            index += 1;
            rows.push((index, String::new()));
            col = 0;
            continue;
        }
        if col == usable {
            rows.push((index, String::new()));
            col = 0;
        }
        rows.last_mut().expect("rows is never empty").1.push(ch);
        col += 1;
        index += 1;
    }
    rows
}

/// Something the header says needs a person, and the line that fixes it.
///
/// The pair travels together so no key has to guess: the header renders
/// `label · fix`, and `ctrl-g` runs `fix` through the prompt exactly as if it had
/// been typed. A label with no command would be a riddle, and a command with no
/// label would be a key that does something unexplained.
#[derive(Debug, Clone)]
pub struct Attention {
    /// What is wrong, e.g. `graph not indexed`.
    pub label: String,
    /// The command that resolves it, e.g. `/kg index`.
    pub fix: String,
}

/// A session the person asked to open, waiting for the loop that owns the file.
///
/// The screen may ask — `/new`, or a row in the sessions picker — but it cannot
/// perform: the `Session` and its single writer live in the run loop, and two
/// writers on one conversation is how a transcript forks. So the request parks
/// here and the loop takes it before drawing the next frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionSwitch {
    /// A conversation that does not exist yet, under the name given.
    New(String),
    /// An existing conversation, by the name `--resume` would take.
    Open(String),
    /// Rename a conversation. The file name is the identity, so this can only be
    /// done by whoever holds the session it names.
    Rename { from: String, to: String },
}

/// A sent message picked in `/rewind`: the one an edit replaces, or the one a
/// fork starts from.
///
/// The screen and the session file are separate lists (slash commands are on
/// screen but not in the file), so the message is found again by its text and
/// by how many identical `you` lines came before it, and `entry` is checked to
/// still hold that text before anything is cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingEdit {
    /// Index into `App::entries` of the original `you` line.
    pub entry: usize,
    /// The original text, as sent.
    pub text: String,
    /// How many earlier `you` lines had exactly this text.
    pub occurrence: usize,
}

/// An untrusted `/cd` destination awaiting an explicit decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCd {
    /// The path exactly as typed, so spaces survive.
    pub raw: String,
}

/// The folders bare `/cd` offers, with the row the arrow keys are on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdPicker {
    /// The folder whose immediate subdirectories are listed.
    pub root: PathBuf,
    /// Sorted subdirectories, already capped by the folder lister.
    pub entries: Vec<PathBuf>,
    /// Index into `entries`.
    pub selected: usize,
}

/// The session screen's state.
#[derive(Debug)]
pub struct App {
    /// Session name (`--resume`, or `session`).
    pub name: String,
    /// Whether the file already existed when the session opened.
    pub resumed: bool,
    /// A session to open as soon as the loop can swap the file it records.
    pub pending_session: Option<SessionSwitch>,
    /// A sent message that `/rewind`'s `e` put back in the composer. The next
    /// submit cuts the session back to just before it, so the model does not
    /// read the old answer beside the edited question.
    pub pending_edit: Option<PendingEdit>,
    /// A sent message `/rewind`'s `f` picked to start a new conversation from.
    /// The run loop writes the fork and opens it, because only it holds the
    /// session file.
    pub pending_fork: Option<PendingEdit>,
    /// A line typed on the brief, waiting for the fresh conversation the loop
    /// opens for it. The brief can stand over a resumed file, and a question
    /// typed at it must not be filed into that file.
    pub pending_prompt: Option<String>,
    /// What the startup screen shows, or `None` for a plain empty transcript.
    pub home: Option<Home>,
    /// Which row of `next` the selection is on.
    pub home_cursor: usize,
    /// The brief is in front. Set at launch (so a session file is history to
    /// continue, not a screen to be dropped into), by `/home`, and cleared by
    /// the first thing that adds to the transcript.
    pub home_visible: bool,
    /// Transcript, oldest first.
    pub entries: Vec<Entry>,
    /// The line being edited.
    pub input: String,
    /// Cursor position, in characters (not bytes).
    pub cursor: usize,
    /// Anchor for the composer's keyboard or mouse selection, in character
    /// indices. `None` when no range is selected; `cursor` is the moving end.
    pub composer_anchor: Option<usize>,
    /// Composer snapshots for Ctrl+Z / redo, oldest first.
    pub input_undo: Vec<(String, usize)>,
    pub input_redo: Vec<(String, usize)>,
    /// Composer text origin, wrap width, scroll offset and visible row count,
    /// cached by the footer drawer so pointer drags map to character indices.
    pub composer_origin: (u16, u16),
    pub composer_usable: usize,
    pub composer_first_row: usize,
    pub composer_visible_rows: usize,
    /// Cell and time of the last press in the composer, so a second press on
    /// the same cell inside [`DOUBLE_CLICK_MS`] selects the word under it.
    pub composer_last_click: Option<(u16, u16, i64)>,
    /// A double click chose a whole word. The release that follows must keep
    /// that range instead of collapsing it to the pressed cell, and a drag
    /// clears the flag so the drag can still extend the selection.
    pub composer_word_selected: bool,
    /// Files read for the next turn. Taken when the turn is sent, so a chip
    /// can never describe something a previous turn already carried.
    pub attachments: Vec<crate::provider::Attachment>,
    /// Previously submitted lines, oldest first.
    pub history: Vec<String>,
    /// Where `history` navigation currently is.
    pub history_pos: Option<usize>,
    /// What was being typed before history navigation started.
    draft: String,
    /// First visible visual line.
    pub scroll: usize,
    /// Whether the view follows new output.
    pub follow: bool,
    /// Screen row the pointer last sat on, absolute. Feeds the one hover
    /// transcript has: the `ctrl-r` hint on the latest expandable header
    /// appears only while the pointer rests on it.
    pub mouse_row: Option<u16>,
    /// Follow-up buttons currently on screen, paired with the entry they hang
    /// under. Ephemeral: cleared when a new turn starts or the context changes,
    /// so a late result can never offer an action on a newer answer.
    pub follow_ups: Vec<(usize, Vec<FollowUp>)>,
    /// Which follow-up button has keyboard focus, when the transcript owns it.
    pub follow_up_focus: Option<usize>,
    /// Screen row each visible follow-up button was drawn on, absolute. Filled
    /// by the drawer so a click can be mapped back to a concrete prompt.
    pub follow_up_rows: Vec<(u16, usize)>,
    /// Screen row of every visible detail header, paired with its entry index.
    /// Filled by the drawer so a click can open a historical reasoning or tool
    /// block, not only the newest one `ctrl-r` can reach.
    pub detail_rows: Vec<(u16, DetailTarget)>,
    /// Visual-line indices (into the last `visual_lines` result) that are
    /// follow-up buttons, paired with their flat button index. Refreshed on
    /// every `visual_lines` call so the drawer and the hit-test agree.
    pub follow_up_line_indices: Vec<(usize, usize)>,
    /// Short-lived footer status, such as a clipboard confirmation.
    pub notification: Option<(String, std::time::Instant)>,
    /// Visual transcript lines being selected by a mouse drag. These are the
    /// current screen coordinates, refreshed from the keys below on every draw.
    pub selection_anchor: Option<usize>,
    pub selection: Option<(usize, usize)>,
    /// Stable identity of the drag endpoints: `(entry index, wrapped row within
    /// that entry)`. Visual indices change when text re-wraps on a resize or a
    /// new turn lands; these do not, so a selection never drifts to a different
    /// passage when the viewport changes.
    selection_anchor_key: Option<(usize, usize)>,
    selection_key: Option<((usize, usize), (usize, usize))>,
    /// Rendered home rows and their selection state, indexed from the top row.
    pub home_selection_anchor: Option<usize>,
    pub home_selection: Option<(usize, usize)>,
    pub home_selection_lines: Vec<String>,
    pub home_selection_origin: (u16, u16),
    pub home_selection_width: u16,
    /// Rendered rows in the right context rail for mouse selection/copy.
    pub rail_selection_anchor: Option<usize>,
    pub rail_selection: Option<(usize, usize)>,
    pub rail_selection_lines: Vec<String>,
    pub rail_selection_origin: (u16, u16),
    pub rail_selection_width: u16,
    /// An untrusted `/cd` destination awaiting an explicit decision. The
    /// chosen mode is applied by the run loop, which has the context and the
    /// session store; the pure state only holds what the person typed.
    pub pending_cd: Option<PendingCd>,
    /// Bare `/cd` opened a list of the current folder's subdirectories. The
    /// run loop owns the keys and applies the selected folder through the same
    /// resolution and trust path as a typed `/cd <path>`.
    pub cd_picker: Option<CdPicker>,
    /// Set when Enter was pressed; the run loop performs the dispatch so the
    /// pure state never needs an `AppContext`.
    pub pending_submit: bool,
    /// Set while a model turn is running on the worker thread.
    pub busy: bool,
    /// The live answer entry the stream is writing, if any. One entry per
    /// turn: deltas append to it, and the finished turn replaces its text
    /// with the authoritative answer before persisting.
    pub stream_answer: Option<usize>,
    /// The first answer entry of the turn in flight. A turn with tool calls
    /// grows several answer segments; the finished turn folds them back
    /// into this one, so the transcript keeps the whole answer in one block
    /// even though the text arrived in pieces around the tools.
    pub stream_answer_first: Option<usize>,
    /// The live thinking entry the stream is writing, if any.
    pub stream_think: Option<usize>,
    /// First transcript index after the latest tool. Reasoning resumed after a
    /// tool belongs in that later phase, before its answer.
    pub stream_reasoning_boundary: Option<usize>,
    /// When the turn in flight started, for the busy line's elapsed time.
    pub turn_started_ms: i64,
    /// Characters that arrived in each of the last eight half-seconds, oldest
    /// first: the live output waveform. Fixed width, so a long turn cannot
    /// grow it; the newest bucket is always the last one.
    pub stream_wave: [u32; crate::motion::WAVE_BUCKETS],
    /// When the newest waveform bucket opened.
    pub stream_wave_at: i64,
    /// When the last delta landed, for the stall read. Zero when the turn has
    /// produced nothing yet.
    pub stream_last_ms: i64,
    /// A write waiting for the person's yes, rendered as a modal.
    pub approval: Option<String>,
    /// The rendered context pane (legacy string).
    pub context: String,
    /// The model the next turn would use, shown beside the prompt. Read from
    /// the config on refresh, not on every frame: a file read per keystroke is
    /// the wrong price for a label.
    pub model: String,
    /// Last provider-reported prompt size and known model window.
    pub context_window_used: Option<u64>,
    /// Post-compaction occupancy for the live session until the next turn
    /// reports its own reading. Scoped by session id so `/new` cannot inherit it.
    pub context_compaction_used: Option<(String, u64)>,
    pub context_window_size: Option<u64>,
    /// Where the active model's context limit came from, if known.
    pub context_window_source: Option<String>,
    pub context_model: String,
    pub context_provider: String,
    pub context_window_override_active: bool,
    pub context_discovery_key: Option<String>,
    pub context_window_cache: std::collections::HashMap<String, u64>,
    /// Reasoning budget currently configured for the selected model.
    pub reasoning_effort: Option<String>,
    /// Plan mode asks for a read-only plan and refuses every proposed write.
    /// What the next turn is for. Five modes, each refusing something.
    pub mode: crate::mode::Mode,
    /// The mode the in-flight turn actually started with. A mode switch while
    /// busy applies to the next prompt, so the border must keep naming this
    /// mode until the turn settles.
    pub turn_mode: Option<crate::mode::Mode>,
    /// How much of it runs unasked.
    pub autonomy: crate::mode::Autonomy,
    /// The graph's state when it needs a person, with the verb that fixes it.
    ///
    /// `None` when the graph is indexed and current — the header shows nothing
    /// rather than repeating counters `/home` already prints.
    pub graph_attention: Option<Attention>,
    /// The background graph index, when launch started one. The home row reads
    /// its stage every frame; see [`crate::tui::graph_index`].
    pub(crate) graph_index: crate::tui::graph_index::GraphIndex,
    /// A graph-status read running off the UI thread (after `/cd`), landed
    /// on the next pass of the loop. The status walk compares every file in
    /// the new root against the index; doing it inline froze the frame
    /// after a move for as long as the new tree took to walk.
    pub(crate) graph_status_rx: Option<std::sync::mpsc::Receiver<crate::tui::GraphStatus>>,
    /// Deferred-launch compute (vault prepare, brief facts, settings,
    /// account) running off the UI thread; landed by the loop drain in
    /// `run_inner`. Launch used to run all of it inline after the first
    /// frame — on a slow or large machine the brief froze with every key
    /// queued unread, Ctrl-C included.
    pub(crate) launch_rx: Option<std::sync::mpsc::Receiver<crate::tui::LaunchCompute>>,
    /// Last graph status actually read. `refresh` reuses it instead of
    /// re-walking the workspace per submit; a fresh read lands off-thread
    /// through `graph_status_rx` and replaces this.
    pub(crate) graph_status: Option<crate::tui::GraphStatus>,
    /// Last resolved provider settings, keyed by a hash of the config they
    /// were resolved from. Resolution walks the credential store; the brief
    /// rebuild after every command paid that walk every time.
    pub(crate) settings_cache: Option<(u64, Result<crate::provider::Settings, String>)>,
    /// The row a running verb is working on, when that verb has one.
    pub(crate) verb_row: Option<crate::tui::graph_index::VerbRow>,
    /// Workspace root, shortened for the header.
    pub root: String,
    /// The folder the session was launched from (`--root`, or the process
    /// working directory). `/cd` moves `root`; this never moves, so the bare
    /// `/cd` list always has one `r reset` row that returns there. Empty until
    /// the run loop records it, which is also what a screen built in a test
    /// sees.
    pub launch_root: PathBuf,
    /// Vault path, shortened for the header.
    pub vault: String,
    /// Last transcript viewport, in characters/lines, for scrolling.
    view_width: usize,
    view_height: usize,
    /// First screen row of the transcript. The composer and header move it; a
    /// mouse drag has to map a terminal row through it, not assume row zero.
    transcript_origin_y: u16,
    /// Bumped whenever the rendered transcript changes. Paired with the width
    /// this is the cache key for the wrapped rows, so an idle frame reuses them.
    visual_revision: u64,
    /// The last wrapped transcript. `Rc` keeps a cache hit O(1): the drawer gets
    /// a cheap handle instead of re-wrapping the whole history every frame.
    visual_cache: VisualCache,
    /// Set by the run loop; quitting is read after the draw.
    pub quit: bool,
    /// First ctrl-c while a turn is running cancels; the second quits. Reset by
    /// any other key, so the two presses must be deliberate.
    pub ctrl_c_armed: bool,
    /// Asked the run loop to drop the in-flight turn and discard its answer.
    pub cancel_turn: bool,
    /// Fuzzy path completion state for @file references.
    pub completion: CompletionState,
    /// The unified `@` picker: skills, agents and file paths in one list.
    pub mentions: MentionState,
    /// The next submitted line should interrupt the running turn and start
    /// immediately instead of waiting behind the answer. Plain Enter steers too;
    /// this only remembers an explicit request until the run loop sees it.
    pub steer_next: bool,
    /// Pending shell command (`!cmd`) awaiting sandbox policy confirmation.
    pub pending_shell: Option<PendingShell>,
    /// `install`/`uninstall` parked for a yes/no answer.
    pub pending_consent: Option<PendingConsent>,
    /// Whether the "not confined" line has been printed this session. Said
    /// once, because it is true of every command and repeating it under each
    /// one would train the reader to skip the line that matters.
    pub sandbox_notice_shown: bool,
    /// UI theme variant
    pub theme: Theme,
    /// Screen reader mode
    pub screen_reader: ScreenReaderMode,
    /// How much reasoning the transcript shows: the `[ui] thinking` key.
    pub thinking_view: ThinkingView,
    /// Whether finished tool rows draw as case-file cards: the
    /// `[ui] tool_cards` key, default on. Off, a tool row renders as the
    /// plain text it always was.
    pub tool_cards: bool,
    /// How much turn structure the default screen carries: calm, focus or
    /// verbose. Persisted under `[ui] detail`.
    pub detail_mode: DetailMode,
    /// Whether the optional Case File rail is toggled on for this session.
    pub dossier: bool,
    /// Terminal width measured on the last frame, used to choose the rail
    /// versus its narrow overlay fallback before a frame is drawn.
    pub screen_width: u16,
    /// Screen row and horizontal span of the context meter when drawn outside
    /// the rail, so a click can open the context surface.
    pub context_hit: Option<(u16, u16, u16)>,
    /// Entry indices whose tool card is currently opened. Membership is
    /// the card's expanded state; a card is inserted at finish when its
    /// kind starts opened (claims and creations do, failed runs do,
    /// exhibits and passing runs do not).
    pub expanded_tools: std::collections::HashSet<usize>,
    /// Per-entry Time-Fold scrub position for edit cards: 0.0 is the
    /// superseded belief made solid, 1.0 (the default) is the current
    /// claim at full emphasis.
    pub fold_pos: std::collections::HashMap<usize, f32>,
    /// Motion policy for live rows. Resolved from the terminal and the stored
    /// accessibility preferences, then read by every draw; no spinner is
    /// advanced by a timer of its own.
    pub motion: crate::motion::MotionPolicy,
    /// Transcript pane
    pub transcript_pane: TranscriptPane,
    /// Tasks pane
    pub tasks_pane: TasksPane,
    /// Real child processes behind the rail.
    pub jobs: Jobs,
    /// Diff pane
    pub diff_pane: DiffPane,
    /// Active pane focus: 0 = transcript, 1 = context, 2 = tasks, 3 = diff
    pub active_pane: u8,
    /// Which pane layout the frame uses (0 = transcript-only, 1 = split).
    pub pane_layout: u8,
    /// Overlay stack for modal UIs
    pub overlay_stack: crate::tui::overlays::OverlayStack,
    /// The `/` dropdown: which commands match the line being typed.
    pub slash: crate::tui::slash::SlashMenu,
    /// The signed-in cloud account, when this machine has one.
    pub account: Option<String>,
    /// The org's recent activity from the last cloud fetch, newest first.
    /// Merged with the local board rows when the brief is rebuilt.
    pub remote_team: Vec<TeamUpdate>,
    /// When the last fetch started, so a rebuild every command cannot become
    /// a poll of the control plane.
    pub team_fetch_at: Option<std::time::Instant>,
    /// The background fetch's answer, drained by the tick loop.
    pub team_remote_tx: mpsc::Sender<Vec<TeamUpdate>>,
    pub team_remote_rx: mpsc::Receiver<Vec<TeamUpdate>>,
    /// The project this machine files sessions under, as `mn projects use`
    /// stored it, resolved to a name once at launch. `None` means the console's
    /// unassigned queue, which is a state worth showing rather than hiding.
    pub project: Option<String>,
    /// Sign-in events from the device-flow thread, and the sender kept beside
    /// the receiver so one attempt does not outlive the channel it reports on.
    pub login_tx: mpsc::Sender<crate::tui::login::LoginEvent>,
    pub login_rx: mpsc::Receiver<crate::tui::login::LoginEvent>,
    /// Set while a device flow is waiting for approval in the browser.
    pub login_busy: bool,
    /// When the current attempt started, so the footer can count the wait. A
    /// sign-in that says nothing for ten minutes reads as a hang.
    pub login_started: Option<std::time::Instant>,
    /// The code and the link of the attempt in flight, drawn above the prompt
    /// until it ends: the transcript's copy can be cleared or scrolled away.
    pub login_prompt: Option<crate::tui::login::LoginPrompt>,
    /// Asked of the waiting thread: set to stop the next poll. Each attempt owns
    /// its own flag, so a cancel cannot reach an attempt that already ended.
    pub login_cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Configuration
    pub config: crate::Config,
    /// Config file path
    pub config_path: std::path::PathBuf,
    /// The invocation's paths and credentials, for an overlay that talks to the
    /// cloud. `None` in a unit test, which must never open the keyring; the run
    /// loop fills it in before the first frame.
    pub ctx: Option<crate::context::AppContext>,
    /// The spawn tree behind the Deck and the Trace. `None` until the run loop
    /// has a workspace context to root the child logs in.
    pub delegator: Option<memnoth_agent::Delegator>,
    /// Children the main agent's `delegate` tool started. They live in the
    /// provider's own delegator, so this is the session's mirror of them for
    /// the Deck and for the transcript rows.
    pub subagents: Vec<crate::tui::agents::ChildInfo>,
    /// The run that represents this session at the root of the tree.
    pub delegation_root: Option<String>,
    /// The child the Focus overlay is showing, chosen in the Deck or Trace.
    pub focus_agent: Option<String>,
    /// Attention request being answered in Focus; it stays in the inbox until
    /// the user successfully sends a response to that child.
    pub focus_attention: Option<String>,
    /// Channel for provider test results from background threads
    pub provider_test_tx: mpsc::Sender<ProviderTestResult>,
    pub provider_test_rx: mpsc::Receiver<ProviderTestResult>,
    /// Channel for hosted MCP token mints finishing on a worker thread. The
    /// mint is one cloud call, so it shares the provider-test shape: the
    /// overlay asks, the run loop drains, and no frame waits on the network.
    pub mcp_token_tx: mpsc::Sender<McpTokenMinted>,
    pub mcp_token_rx: mpsc::Receiver<McpTokenMinted>,
    /// A mint already in flight, so a second press cannot spawn a second one.
    pub mcp_token_inflight: bool,
    /// A mint that finished while no `/mcps` overlay was open. The next open
    /// applies it, so the answer is not lost with the screen that asked.
    pub pending_mcp_token: Option<McpTokenMinted>,
    /// Set by `/mcps` when a token was asked for while signed out. The login
    /// success site consumes it and starts the mint it was waiting for.
    pub mint_token_after_login: bool,
    /// Channel for provider model lists, fetched off the UI thread. A
    /// synchronous fetch here blocks the frame, which is how `/model` used to
    /// freeze for the length of an eight-second timeout.
    pub models_tx: mpsc::Sender<ModelsLoaded>,
    pub models_rx: mpsc::Receiver<ModelsLoaded>,
    /// The last list each provider published, shared by every surface that
    /// needs it. The overlay used to own the only copy, so opening it again
    /// threw the list away and asked the network a second time.
    pub model_cache: BTreeMap<String, CachedModels>,
    /// Providers with a list request in flight, so a keypress cannot spawn a
    /// second request for the same list.
    pub models_inflight: BTreeSet<String>,
    /// Monotonic request id, and the newest id issued per provider. A response
    /// older than the newest request is stale: invalidating a cache on a key
    /// change must not let the pre-key 401 overwrite the post-key list.
    model_request_seq: u64,
    model_latest: BTreeMap<String, u64>,
    /// Verbs run off the UI thread, and their answers come back here.
    ///
    /// `/stats` makes two cloud calls with a 30-second timeout each. On the UI
    /// thread that froze the screen for up to a minute, which reads as a hang
    /// rather than as a slow network.
    pub verb_tx: mpsc::Sender<VerbDone>,
    pub verb_rx: mpsc::Receiver<VerbDone>,
    /// Progress from an in-process verb (e.g. `kg index`). The host owns the
    /// terminal, so these never go to stderr: they arrive here and are drawn
    /// as a bounded overlay instead of corrupting the transcript.
    pub progress_tx: mpsc::Sender<String>,
    pub progress_rx: mpsc::Receiver<String>,
    pub progress_lines: VecDeque<String>,
    pub progress_hidden: bool,
    /// The line whose verb is still running, so a second one is refused by name
    /// instead of interleaving its answer with the first.
    pub running_verb: Option<String>,
    /// Surface back stack: surfaces visited since the last root return.
    pub back_stack: Vec<String>,
    /// Current focus owner: which surface owns the composer and input.
    pub focus_owner: String,
    /// Surface shell: eight surfaces, focus owner, back stack.
    pub surface: crate::tui::surface::Surface,
    /// Focus owner for the surface shell.
    pub surface_focus: crate::tui::surface::FocusOwner,
    /// Surface back stack as structured entries.
    pub surface_back: Vec<crate::tui::surface::BackEntry>,
    /// Keymap table for the surface shell.
    pub surface_keymap: crate::tui::keymap::Keymap,
    /// Keymap overrides: key chord → command name, persisted per machine.
    pub keymap: Option<std::collections::HashMap<String, String>>,
}
/// Result of a provider connection test
#[derive(Debug, Clone)]
pub struct ProviderTestResult {
    pub index: usize,
    /// Preset the test ran against. The row is found by this, not by `index`:
    /// the list is re-sorted on reload, so a position recorded when the thread
    /// started can point at a different provider when the answer lands.
    pub provider: String,
    pub success: bool,
    pub message: String,
    pub model_count: usize,
    pub timestamp: String,
}

/// One hosted MCP token mint, finished on its own thread. The result is the
/// cloud client's own, carried whole so the overlay can tell a zero balance
/// (402) from any other refusal without re-reading an error string.
#[derive(Debug, Clone)]
pub struct McpTokenMinted {
    pub result: Result<memnoth_cloud_client::McpTokenResponse, memnoth_cloud_client::CloudError>,
}

/// How long a fetched model list stays authoritative before the next open
/// refreshes it. Long enough that browsing does not hit the network each time,
/// short enough that a changed catalogue is seen the same day.
pub const MODEL_LIST_TTL: std::time::Duration = std::time::Duration::from_secs(300);

/// One provider's last model list, including the failure that replaced it.
#[derive(Debug, Clone)]
pub struct CachedModels {
    pub models: Vec<crate::provider::ProviderModel>,
    /// `Some` when the last request failed; `models` is then the previous
    /// successful answer, not an empty list that reads as "no models".
    pub error: Option<String>,
    pub fetched_at: std::time::Instant,
}

/// One provider's own `GET /models`, as it came back.
#[derive(Debug, Clone)]
pub struct ModelsLoaded {
    /// Request that produced this answer, so a superseded request cannot write
    /// over a newer one.
    pub request_id: u64,
    /// Preset name the list belongs to (`kilo`, `anthropic`, …).
    pub provider: String,
    pub models: Vec<crate::provider::ProviderModel>,
    /// `Some` when the fetch failed; `models` is then empty and must not be read
    /// as "this provider has no models".
    pub error: Option<String>,
}

/// A verb's answer, arriving from the thread that ran it.
///
/// The prompt travels with it: the answer is written against the line that asked
/// for it, and the line was cleared the moment Enter was pressed.
#[derive(Debug)]
pub struct VerbDone {
    pub prompt: String,
    pub result: Result<crate::output::Outcome, String>,
    /// The directory tab this verb opens on success, carried so a failed list
    /// can still open the same page instead of only reporting an error.
    /// `None` for every verb that is not a directory list.
    pub(crate) directory: Option<crate::tui::overlays::DirectoryTab>,
    /// A live `/compact` answer: the summary, replacement messages and loss
    /// record applied by `finish_verb` on the UI thread. `None` for all other
    /// verbs.
    pub(crate) compacted: Option<Box<crate::tui::commands::compact::TuiCompaction>>,
}

/// What a call was for, read from the provider's tool name.
///
/// The fold counts by this instead of by the words at the front of a row: the
/// label producer once changed vocabulary and silently zeroed a counter, and a
/// grammar that can drift from its own count is not a grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallKind {
    Read,
    Edit,
    Search,
    Graph,
    Memory,
    Shell,
    Delegate,
    Other,
}

impl CallKind {
    pub(crate) fn of(entry: &Entry) -> Self {
        if let Some(name) = entry.tool_name.as_deref().filter(|name| !name.is_empty()) {
            return Self::from_name(name);
        }
        // A row recorded before the provider name was kept still starts with
        // the verb the reader was given.
        let text = entry.text.as_str();
        if text.starts_with("Read ") || text.starts_with("read file ") {
            Self::Read
        } else if text.starts_with("Edit ") {
            Self::Edit
        } else if text.starts_with("Search ") || text.contains(" search") {
            // `kg search`, `vault search`, `mem search`: a search is a search
            // whichever store it reads.
            Self::Search
        } else if text.starts_with("Run ") || text.starts_with("bash ") {
            Self::Shell
        } else if text.starts_with("kg ") {
            Self::Graph
        } else if text.starts_with("vault ") || text.starts_with("mem ") {
            Self::Memory
        } else {
            Self::Other
        }
    }

    fn from_name(name: &str) -> Self {
        match name {
            "read_file" | "read" => Self::Read,
            "edit_file" | "write_file" | "apply_patch" | "edit" | "write" | "create_dir"
            | "mkdir" => Self::Edit,
            "delegate" => Self::Delegate,
            "bash" | "shell" | "run_command" | "exec" => Self::Shell,
            other if other.contains("search") || other.contains("grep") => Self::Search,
            other if other.starts_with("kg_") => Self::Graph,
            other if other.starts_with("vault_") || other.starts_with("mem_") => Self::Memory,
            _ => Self::Other,
        }
    }
}

/// The counts a finished turn earned, in one order for every fold path.
fn fold_parts(run: &[&Entry]) -> Vec<String> {
    let count = |kind: CallKind| {
        run.iter()
            .filter(|entry| CallKind::of(entry) == kind)
            .count()
    };
    let mut parts = Vec::new();
    for (kind, one, many) in [
        (CallKind::Read, "read", "reads"),
        (CallKind::Edit, "edit", "edits"),
        (CallKind::Search, "search", "searches"),
        (CallKind::Graph, "graph query", "graph queries"),
        (CallKind::Memory, "memory lookup", "memory lookups"),
        (CallKind::Shell, "command", "commands"),
        (CallKind::Delegate, "child", "children"),
    ] {
        let count = count(kind);
        if count > 0 {
            parts.push(format!("{count} {}", if count == 1 { one } else { many }));
        }
    }
    parts
}

/// The text after a verb, when the row carries one.
fn after_verb<'a>(text: &'a str, verb: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(verb)?;
    let rest = rest.strip_prefix(' ').unwrap_or(rest).trim();
    (!rest.is_empty()).then_some(rest)
}

/// The row for a call that is still running, in the present tense: `Reading
/// src/tui/app.rs`. Present tense for live work and counts for finished work,
/// so the tense itself says whether the row is still moving.
fn live_call_label(entry: &Entry) -> String {
    let text = entry.text.as_str();
    let verb = match CallKind::of(entry) {
        CallKind::Read => Some(("Read", "Reading")),
        CallKind::Edit => Some(("Edit", "Editing")),
        CallKind::Search => Some(("Search", "Searching")),
        CallKind::Shell => Some(("Run", "Running")),
        _ => None,
    };
    if let Some((done, doing)) = verb
        && let Some(target) = after_verb(text, done)
    {
        return format!("{doing} {}", clip_plain(target, 60));
    }
    // A row that still holds raw provider arguments names the file it is on.
    if let Some((_, rest)) = text.split_once("{\"path\":\"")
        && let Some(path) = rest.split('"').next()
        && !path.is_empty()
    {
        return format!("Reading {path}");
    }
    match CallKind::of(entry) {
        CallKind::Graph => "Querying the code graph".to_string(),
        CallKind::Memory => "Searching memory".to_string(),
        CallKind::Delegate => "Delegating".to_string(),
        _ => text.to_string(),
    }
}

/// One Work summary for a turn. Live work names what is running and its age;
/// finished work counts what happened, so ten calls occupy one calm row.
/// Failures and interrupted calls are named rather than folded into success.
fn work_group_summary(entries: &[&Entry], width: usize, live_entry: Option<&Entry>) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let calls = entries.len();
    if let Some(current) = live_entry {
        let elapsed = (crate::session::now_ms() - current.at_ms).max(0) / 1000;
        let age = if elapsed < 60 {
            format!("{elapsed}s")
        } else {
            format!("{}m {:02}s", elapsed / 60, elapsed % 60)
        };
        let label = live_call_label(current);
        let more = calls.saturating_sub(1);
        let activity = if more == 0 {
            format!("Working · {label} · {age}")
        } else {
            format!(
                "Working · {label} · +{more} {} · {age}",
                plural(more, "step")
            )
        };
        return crate::output::ellipsize(&activity, width);
    }

    let mut parts = vec![format!("{calls} {}", plural(calls, "step"))];
    parts.extend(fold_parts(entries));
    let failed = entries
        .iter()
        .filter(|entry| entry.role == EntryRole::ToolFailed)
        .count();
    if failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    let interrupted = entries
        .iter()
        .filter(|entry| entry.role == EntryRole::ToolInterrupted)
        .count();
    if interrupted > 0 {
        parts.push(format!("{interrupted} interrupted"));
    }
    let body = parts.join(" · ");
    crate::output::ellipsize(&format!("Work · {body}"), width)
}

/// Preview lines a settled compaction card shows before it folds to a hint.
pub const COMPACTION_PREVIEW_LINES: usize = 10;

/// The compaction card's two token totals: `790.3k in · 3.1k out`.
/// A total the provider did not report is prefixed with `~` because it is a
/// character estimate, never presented as metered usage.
pub(crate) fn compaction_stats(
    input: u64,
    output: u64,
    input_estimated: bool,
    output_estimated: bool,
) -> String {
    format!(
        "{}{} in · {}{} out",
        if input_estimated { "~" } else { "" },
        compact_tokens(input),
        if output_estimated { "~" } else { "" },
        compact_tokens(output)
    )
}

/// A subagent role name as it is shown in chat: `general-purpose` becomes
/// `General-purpose`, `scout` becomes `Scout`. Empty names stay `Agent`.
pub(crate) fn agent_display_name(raw: &str) -> String {
    let raw = raw.trim().replace('_', " ");
    let raw = raw.trim();
    if raw.is_empty() {
        return "Agent".to_string();
    }
    let mut chars = raw.chars();
    let first = chars
        .next()
        .unwrap_or('A')
        .to_uppercase()
        .collect::<String>();
    format!("{first}{}", chars.as_str())
}

/// A delegated child's duration in the compact chat style: `0.4s`, `12s`,
/// `2m 05s` — never an invented precision beyond a tenth of a second.
pub(crate) fn format_agent_duration(ms: i64) -> String {
    let ms = ms.max(0);
    if ms < 60_000 {
        let tenths = if ms < 100 { 1 } else { (ms + 50) / 100 };
        if tenths < 100 {
            format!("{}.{}s", tenths / 10, tenths % 10)
        } else {
            format!("{}s", (ms + 500) / 1000)
        }
    } else {
        let secs = (ms + 500) / 1000;
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

/// One or two finished stats for a child: duration always, then tokens when
/// measured/estimated, else tool calls. Never more than two.
pub(crate) fn format_agent_stats(
    duration_ms: i64,
    usage: Option<crate::provider::SubagentUsage>,
) -> String {
    let mut parts = vec![format_agent_duration(duration_ms)];
    if let Some(usage) = usage {
        if usage.tokens > 0 {
            parts.push(format!(
                "{}{} tok",
                if usage.estimated { "~" } else { "" },
                compact_tokens(usage.tokens)
            ));
        } else if usage.tool_calls > 0 {
            parts.push(format!(
                "{} {}",
                usage.tool_calls,
                if usage.tool_calls == 1 {
                    "tool"
                } else {
                    "tools"
                }
            ));
        }
    }
    parts.join(" · ")
}

/// Compact token count for a single row: `840`, `2.1k`, `1.3m`.
pub(crate) fn compact_tokens(tokens: u64) -> String {
    if tokens < 1_000 {
        tokens.to_string()
    } else if tokens < 1_000_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        format!("{:.1}m", tokens as f64 / 1_000_000.0)
    }
}

fn plural(count: usize, singular: &str) -> String {
    if count == 1 {
        singular.to_string()
    } else {
        format!("{singular}s")
    }
}

/// A tool row named by its target rather than by the provider's function
/// name: `Read src/tui/app.rs` is a fact; `read_file` is an implementation
/// detail the person should not have to decode.
fn tool_label(name: &str, input: &serde_json::Value) -> String {
    let text = |key: &str| input[key].as_str().unwrap_or_default().trim();
    match name {
        "read_file" if !text("path").is_empty() => format!("Read {}", clip_plain(text("path"), 72)),
        "edit_file" if !text("path").is_empty() => {
            format!("Edit {}", clip_plain(text("path"), 72))
        }
        "write_file" if !text("path").is_empty() => {
            format!("Write {}", clip_plain(text("path"), 72))
        }
        "create_dir" if !text("path").is_empty() => {
            format!("Create {}/", clip_plain(text("path"), 72))
        }
        "delegate" if !text("task").is_empty() => {
            let name = text("name");
            if name.is_empty() {
                format!("Delegate {}", clip_plain(text("task"), 64))
            } else {
                format!(
                    "Delegate {} · {}",
                    clip_plain(name, 20),
                    clip_plain(text("task"), 56)
                )
            }
        }
        "kg_index" => "Build code graph".to_string(),
        "vault_remember" if !text("name").is_empty() => {
            format!("Remember {}", clip_plain(text("name"), 64))
        }
        "kg_search" if !text("query").is_empty() => {
            format!("Search code graph for {}", clip_plain(text("query"), 56))
        }
        "kg_refs" | "kg_references" if !text("symbol").is_empty() => {
            format!("Find references to {}", clip_plain(text("symbol"), 56))
        }
        "kg_impact" if !text("symbol").is_empty() => {
            format!("Impact of {}", clip_plain(text("symbol"), 56))
        }
        "mem_search" | "vault_search" if !text("query").is_empty() => {
            format!("Search memory for {}", clip_plain(text("query"), 56))
        }
        "bash" | "shell" | "run_command" if !text("command").is_empty() => {
            format!("Run {}", clip_plain(text("command"), 64))
        }
        _ => capitalise(crate::provider::describe_call(name, input)),
    }
}

/// Build the card payload from a call's validated arguments, at the
/// moment the input delta lands. Only fields the schema actually carries
/// become card fields: `edit_file` is `{path, old?, new}` (empty `old` is
/// its create form, and there is no separate write tool), `read_file` is
/// `{path, start?, end?}`, `run_command` is `{command, timeout_ms?}`.
/// Aliases are the ones `tool_label` already answers to. A shell card
/// starts with no tail or outcome: those are finish-time facts, and
/// `finish_tool_call` completes them.
fn tool_card_from_input(name: &str, input: &serde_json::Value, at_ms: i64) -> Option<ToolCard> {
    let text = |key: &str| input[key].as_str().unwrap_or_default().trim().to_string();
    match name {
        "read_file" | "fs_read" | "read" => {
            let path = text("path");
            if path.is_empty() {
                return None;
            }
            // Only a range the call actually asked for is a range: a lone
            // `start` reads to the clamped prefix, so its end is not known
            // here and claiming `start..start` would invent it.
            let range = match (input["start"].as_u64(), input["end"].as_u64()) {
                (Some(start), Some(end)) => Some((
                    u32::try_from(start).unwrap_or(u32::MAX),
                    u32::try_from(end).unwrap_or(u32::MAX),
                )),
                _ => None,
            };
            Some(ToolCard::Read {
                items: vec![(path, range)],
            })
        }
        "write_file" => {
            let path = text("path");
            if path.is_empty() {
                return None;
            }
            let new = input["content"].as_str().unwrap_or_default().to_string();
            Some(ToolCard::Write {
                path,
                new,
                replaced: false,
            })
        }
        "edit_file" | "fs_write" | "write" => {
            let path = text("path");
            if path.is_empty() {
                return None;
            }
            let new = input["new"].as_str().unwrap_or_default().to_string();
            let old = input["old"].as_str().unwrap_or_default();
            if old.is_empty() {
                Some(ToolCard::Write {
                    path,
                    new,
                    replaced: false,
                })
            } else {
                Some(ToolCard::Edit {
                    path,
                    old: old.to_string(),
                    new,
                    at_ms,
                })
            }
        }
        "run_command" | "bash" | "shell" | "command" => {
            let cmd = text("command");
            if cmd.is_empty() {
                return None;
            }
            Some(ToolCard::Shell {
                cmd,
                tail: String::new(),
                ok: false,
                secs: None,
            })
        }
        _ => None,
    }
}

/// The last eight lines of a shell result: enough to recognise the run by,
/// not the whole log the row used to summarise as a character count.
pub(crate) fn shell_tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let skip = lines.len().saturating_sub(8);
    lines[skip..].join("\n")
}

/// A fallback label still has to read as a row rather than as a function
/// name: the first letter is the only thing a provider's own vocabulary
/// cannot supply.
fn capitalise(text: String) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => text,
    }
}

/// What a finished tool actually produced, in the space of one row: a test
/// count, diff shape, or the first useful line. Character counts told the
/// reader nothing they could act on.
fn tool_result_summary(output: &str, failed: bool) -> String {
    if failed {
        let first = output.lines().find(|line| !line.trim().is_empty());
        return match first {
            Some(line) => format!("failed · {}", clip_plain(line.trim(), 64)),
            None => "failed".to_string(),
        };
    }
    if let Some(position) = output.find("test result: ok. ")
        && let Some(number) = output[position + 16..].split_whitespace().next()
        && number.chars().all(|ch| ch.is_ascii_digit())
    {
        return format!("{number} passed");
    }
    if output.contains("diff --git ") {
        let added = output
            .lines()
            .filter(|line| line.starts_with('+') && !line.starts_with("+++"))
            .count();
        let removed = output
            .lines()
            .filter(|line| line.starts_with('-') && !line.starts_with("---"))
            .count();
        return format!("+{added} −{removed}");
    }
    // Unknown output stays behind the expander. The row reports its size, not
    // its contents, so a file or secret cannot leak into the transcript.
    let lines = output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count();
    if lines == 0 {
        "completed · empty result".to_string()
    } else {
        format!("completed · {lines} {}", plural(lines, "line"))
    }
}

/// The one row a finished run of calls folds into. It counts what happened,
/// not how many lines each tool happened to print.
/// One waveform bucket in milliseconds. The width itself is defined once, in
/// [`crate::motion::WAVE_BUCKET`]; this is only the arithmetic form.
fn bucket_ms() -> i64 {
    (crate::motion::WAVE_BUCKET.as_millis() as i64).max(1)
}

/// How long a live turn may be silent before the status row says it is
/// waiting on the model instead of implying progress.
pub const STALL_AFTER_MS: i64 = 6_000;

fn clip_plain(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The one line of reasoning a collapsed header can afford.
///
/// The first sentence that actually says something: markdown markers and code
/// fences stripped, the opening connective kept (it is how thought reads), and
/// cut at the first sentence boundary. `None` for a block with nothing usable,
/// so the header falls back to its duration instead of printing a stray dash.
fn reasoning_gist(text: &str) -> Option<String> {
    let body = text
        .lines()
        .map(str::trim)
        .map(|line| line.trim_start_matches(['#', '-', '*', '>', '`', ' ']))
        .find(|line| line.chars().count() >= 12)?;
    let end = body
        .find(['.', '!', '?', ':'])
        .map_or(body.len(), |at| at + 1);
    let gist = body[..end].trim();
    (!gist.is_empty()).then(|| gist.to_string())
}

/// The rounded duration a settled reasoning header prints. Shared with the
/// duplicate key, so two headers that show the same time compare equal.
fn thinking_duration(elapsed: i64) -> String {
    if elapsed < 1_000 {
        "<1s".to_string()
    } else if elapsed < 10_000 {
        format!("{:.1}s", elapsed as f64 / 1000.0)
    } else if elapsed < 60_000 {
        format!("{}s", elapsed / 1000)
    } else {
        format!("{}m {:02}s", elapsed / 60_000, (elapsed / 1000) % 60)
    }
}

/// A failure row names the host, not an API path. A URL is an endpoint to copy
/// by mistake and a string that tells a person nothing about what to do next;
/// the host alone still says which provider failed.
fn error_display_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(scheme) = rest.find("://") {
        let start = rest[..scheme]
            .rfind(char::is_whitespace)
            .map_or(0, |at| at + 1);
        out.push_str(&rest[..start]);
        let after = &rest[scheme + 3..];
        let host_end = after
            .find(|ch: char| matches!(ch, '/' | '?' | '#') || ch.is_whitespace())
            .unwrap_or(after.len());
        out.push_str(&after[..host_end]);
        // Drop the whole path, not just its scheme: the rest of the notice
        // resumes at the first space after the endpoint.
        let tail = &after[host_end..];
        let skip = tail.find(char::is_whitespace).unwrap_or(tail.len());
        rest = &tail[skip..];
    }
    out.push_str(rest);
    out
}

/// The compact notice: what happened on one line, what to do on the next.
/// Both are wrapped to the pane, so neither is cut at the frame edge.
fn error_display_lines(text: &str, width: usize) -> Vec<ratatui::text::Line<'static>> {
    let plain = error_display_text(text);
    let parts: Vec<&str> = if let Some(at) = plain.find(". ") {
        vec![&plain[..at + 1], &plain[at + 2..]]
    } else {
        vec![&plain]
    };
    parts
        .into_iter()
        .flat_map(|part| wrap_text(part, width))
        .map(ratatui::text::Line::from)
        .collect()
}

fn bounded_tool_detail(text: &str) -> String {
    const LIMIT: usize = 4_000;
    let redacted = memnoth_auth::redaction::redact_token(text);
    let mut chars = redacted.chars();
    let prefix: String = chars.by_ref().take(LIMIT).collect();
    if chars.next().is_some() {
        format!("{prefix}\n… detail truncated …")
    } else {
        prefix
    }
}

impl App {
    /// Put the live index stage on the graph row, one frame at a time.
    ///
    /// The value is rebuilt rather than mutated: the spinner is chosen from
    /// the clock, so the row moves even while the indexer is between reports.
    /// While a rebuild runs, the manual `/kg index` step is not offered — it is
    /// already happening.
    pub fn sync_live(&mut self, room: usize) {
        let graph = self
            .graph_index
            .live()
            .map(|live| live.value(room, &self.motion));
        let row = self
            .verb_row
            .as_ref()
            .map(|row| (row.label(), row.value(room, &self.motion)));
        let Some(home) = &mut self.home else {
            return;
        };
        if let Some(value) = graph {
            if let Some(fact) = home.facts.iter_mut().find(|fact| fact.label == "graph") {
                fact.value = value;
                fact.state = HomeState::Working;
            }
            home.steps.retain(|step| step.command != "/kg index");
        }
        if let Some((label, value)) = row
            && let Some(fact) = home.facts.iter_mut().find(|fact| fact.label == label)
        {
            fact.value = value;
            fact.state = HomeState::Working;
        }
    }

    /// Mark the row a verb is working on, so the home says which fact is in
    /// motion instead of only the footer naming a command.
    ///
    /// Only verbs that own a row and can take measurable time are mapped; a
    /// stage that appears for a verb that finishes in a millisecond would be
    /// decoration, not information.
    pub fn note_verb(&mut self, prompt: &str) {
        use crate::tui::graph_index::VerbRow;
        let mut words = prompt.split_whitespace();
        let verb = words.next().unwrap_or_default();
        let action = words.next().unwrap_or_default();
        let row = match (verb, action) {
            ("/vault", "init") => VerbRow::new("vault", "creating vault"),
            ("/vault", "sync") => VerbRow::new("vault", "syncing beliefs"),
            ("/vault", "remember") => VerbRow::new("vault", "writing belief"),
            ("/vault", "import") => VerbRow::new("vault", "reading beliefs"),
            ("/vault", _) => VerbRow::new("vault", "opening vault"),
            ("/doctor", _) | ("/sandbox", _) => VerbRow::new("sandbox", "probing backend"),
            _ => return,
        };
        self.verb_row = Some(row);
    }

    pub fn notify(&mut self, message: impl Into<String>, duration: std::time::Duration) {
        self.notification = Some((message.into(), std::time::Instant::now() + duration));
    }

    /// Re-resolve motion after the screen-reader preference changed. The TUI
    /// always has a terminal; the environment variables and the preference are
    /// what decide whether it may animate.
    pub fn refresh_motion(&mut self) {
        self.motion = crate::motion::from_env(true, self.screen_reader != ScreenReaderMode::Off);
    }

    /// What the current turn is doing, inferred from the same entries the
    /// transcript draws. Approval outranks a tool, a live tool outranks text:
    /// the row names the thing the person is waiting on.
    pub fn turn_phase(&self) -> TurnPhase {
        if self.approval.is_some() || self.pending_shell.is_some() || self.pending_consent.is_some()
        {
            TurnPhase::WaitingForApproval
        } else if self.entries.iter().any(|entry| {
            entry.live
                && matches!(
                    entry.role,
                    EntryRole::Tool
                        | EntryRole::ToolDone
                        | EntryRole::ToolFailed
                        | EntryRole::ToolInterrupted
                )
        }) {
            TurnPhase::RunningTools
        } else if self.stream_answer.is_some() {
            TurnPhase::Streaming
        } else if self.stream_think.is_some() {
            TurnPhase::Thinking
        } else {
            TurnPhase::Waiting
        }
    }

    /// The name of the tool the turn is waiting on, when there is exactly one
    /// useful answer. The row text starts with the provider's tool name.
    pub fn live_tool_name(&self) -> Option<&str> {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.live && entry.role == EntryRole::Tool)
            .and_then(|entry| entry.text.split(" · ").next())
            .map(str::trim)
            .filter(|name| !name.is_empty())
    }

    /// Set the reasoning display and persist it.
    ///
    /// One place writes the preference, so the slash command, the palette row
    /// and `mn config set ui.thinking` cannot end up with three answers. The
    /// return value says whether it outlived the session.
    pub fn set_thinking(&mut self, view: ThinkingView) -> bool {
        self.thinking_view = view;
        self.touch_visual();
        self.config.ui.get_or_insert_default().thinking = Some(view.as_str().to_string());
        self.config.save(&self.config_path).is_ok()
    }

    /// Set the case-file card rendering and persist it, like the other
    /// `[ui]` preferences (`set_thinking` is the pattern). The return
    /// value says whether it outlived the session.
    pub fn set_tool_cards(&mut self, enabled: bool) -> bool {
        self.tool_cards = enabled;
        self.touch_visual();
        self.config.ui.get_or_insert_default().tool_cards = Some(enabled);
        self.config.save(&self.config_path).is_ok()
    }

    /// Set the default transcript detail and persist it under `[ui] detail`.
    pub fn set_detail_mode(&mut self, mode: DetailMode) -> bool {
        self.detail_mode = mode;
        self.touch_visual();
        self.config.ui.get_or_insert_default().detail = Some(mode.as_str().to_string());
        self.config.save(&self.config_path).is_ok()
    }

    /// Set the optional Case File rail preference under `[ui] dossier`.
    pub fn set_dossier(&mut self, enabled: bool) -> bool {
        self.dossier = enabled;
        self.touch_visual();
        self.config.ui.get_or_insert_default().dossier = Some(enabled);
        self.config.save(&self.config_path).is_ok()
    }

    /// Toggle the Case File rail: on focuses the transcript column, off
    /// returns to the ordinary context glance.
    pub fn toggle_dossier(&mut self) -> bool {
        let next = !self.dossier;
        if next {
            self.active_pane = 0;
            self.pane_layout = 0;
        }
        self.set_dossier(next)
    }

    /// The current turn's evidence summary for the Case File rail. Only real
    /// facts from this turn's entries are printed; an absent section is omitted
    /// rather than rendered as a zero.
    pub fn dossier_lines(&self, width: usize) -> Vec<String> {
        if self.entries.is_empty() {
            return vec!["no turn yet".to_string()];
        }
        let (start, end) = self.turn_range(self.entries.len() - 1);
        let turn_entries = &self.entries[start..end];
        let thinking: Vec<&Entry> = turn_entries
            .iter()
            .filter(|entry| entry.role == EntryRole::Thinking)
            .collect();
        let work: Vec<&Entry> = turn_entries
            .iter()
            .filter(|entry| Self::is_work_role(entry.role))
            .collect();
        let live = turn_entries
            .iter()
            .any(|entry| entry.live || entry.role == EntryRole::Tool);
        let mut lines = Vec::new();
        let turn_line = if live || self.busy {
            let started = if self.turn_started_ms > 0 {
                self.turn_started_ms
            } else {
                turn_entries
                    .iter()
                    .filter(|entry| entry.at_ms > 0)
                    .map(|entry| entry.at_ms)
                    .min()
                    .unwrap_or_else(crate::session::now_ms)
            };
            let elapsed = (crate::session::now_ms() - started).max(0);
            format!("Turn · working · {}", thinking_duration(elapsed))
        } else {
            "Turn · settled".to_string()
        };
        lines.push(turn_line);
        if !thinking.is_empty() {
            let live_mark = if thinking.iter().any(|entry| entry.live) {
                " · live"
            } else {
                ""
            };
            lines.push(format!(
                "Reasoning · {} {}{live_mark}",
                thinking.len(),
                plural(thinking.len(), "phase")
            ));
        }
        if !work.is_empty() {
            let failed = work
                .iter()
                .filter(|entry| entry.role == EntryRole::ToolFailed)
                .count();
            let interrupted = work
                .iter()
                .filter(|entry| entry.role == EntryRole::ToolInterrupted)
                .count();
            let mut detail = format!("Work · {} {}", work.len(), plural(work.len(), "step"));
            if failed > 0 {
                detail.push_str(&format!(" · {failed} failed"));
            }
            if interrupted > 0 {
                detail.push_str(&format!(" · {interrupted} interrupted"));
            }
            lines.push(detail);
        }
        // Files touched in this turn, with honest added/removed line counts
        // from the payload the calls carried.
        let mut files: Vec<(String, usize, usize)> = Vec::new();
        for entry in &work {
            let Some(card) = &entry.card else { continue };
            match card {
                ToolCard::Edit { path, old, new, .. } => {
                    let added = new.lines().count();
                    let removed = old.lines().count();
                    if let Some(row) = files.iter_mut().find(|(known, _, _)| known == path) {
                        row.1 += added;
                        row.2 += removed;
                    } else {
                        files.push((path.clone(), added, removed));
                    }
                }
                ToolCard::Write { path, new, .. } => {
                    let added = new.lines().count();
                    if let Some(row) = files.iter_mut().find(|(known, _, _)| known == path) {
                        row.1 += added;
                    } else {
                        files.push((path.clone(), added, 0));
                    }
                }
                _ => {}
            }
        }
        if !files.is_empty() {
            lines.push(format!("Files · {} changed", files.len()));
            for (path, added, removed) in files.iter().take(4) {
                let shown = crate::output::ellipsize(path, width.saturating_sub(10).max(8));
                lines.push(format!("  {shown} +{added} -{removed}"));
            }
            if files.len() > 4 {
                lines.push(format!("  +{} more files", files.len() - 4));
            }
        }
        let shell: Vec<&ToolCard> = work
            .iter()
            .filter_map(|entry| match &entry.card {
                Some(card @ ToolCard::Shell { .. }) => Some(card),
                _ => None,
            })
            .collect();
        if !shell.is_empty() {
            let mut passed = 0usize;
            let mut failed = 0usize;
            for card in &shell {
                if let ToolCard::Shell { ok, .. } = card {
                    if *ok {
                        passed += 1;
                    } else {
                        failed += 1;
                    }
                }
            }
            let mut text = format!("Checks · {passed} passed");
            if failed > 0 {
                text.push_str(&format!(" · {failed} failed"));
            }
            lines.push(text);
        }
        // Vault / memory calls are named only when they happened.
        let mut memory_total = 0usize;
        let mut beliefs = 0usize;
        for entry in &work {
            let name = entry
                .tool_name
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if name.starts_with("vault_") || name.starts_with("mem_") {
                memory_total += 1;
                if name.contains("remember")
                    || name.contains("add_fact")
                    || name.contains("supersede")
                    || name.contains("forget")
                    || name.contains("correct")
                {
                    beliefs += 1;
                }
            }
        }
        if beliefs > 0 {
            lines.push(format!("Beliefs · {beliefs} updated"));
        }
        let lookups = memory_total.saturating_sub(beliefs);
        if lookups > 0 {
            lines.push(format!("Memory · {lookups} lookups"));
        }
        if let (Some(used), Some(window)) = (self.context_window_used, self.context_window_size)
            && window > 0
        {
            let pct = ((used as f64 / window as f64) * 100.0).round().min(100.0) as usize;
            lines.push(format!(
                "Context · {pct}% · {}/{}",
                compact_tokens(used),
                compact_tokens(window)
            ));
        } else if let Some(used) = self.context_window_used {
            lines.push(format!("Context · {} used", compact_tokens(used)));
        }
        lines
            .into_iter()
            .map(|line| crate::output::ellipsize(&line, width.max(1)))
            .collect()
    }

    /// The full unfurled transcript for the pager: every entry's text, tool
    /// detail, reasoning body and evidence footer, regardless of collapse.
    pub fn transcript_pager_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for entry in &self.entries {
            let marker = match entry.role {
                EntryRole::User => "›",
                EntryRole::Answer => "◆",
                EntryRole::Thinking => "◇",
                EntryRole::Error => "✗",
                EntryRole::Info => "·",
                EntryRole::Agent => "↳",
                EntryRole::Compaction => "▣",
                EntryRole::Tool
                | EntryRole::ToolDone
                | EntryRole::ToolFailed
                | EntryRole::ToolInterrupted => "•",
            };
            let mut first = true;
            for line in entry.text.lines() {
                if first {
                    out.push(format!("{marker} {line}"));
                    first = false;
                } else {
                    out.push(format!("  {line}"));
                }
            }
            if entry.text.is_empty() {
                out.push(marker.to_string());
            }
            if let Some(detail) = &entry.tool_detail {
                for line in detail.lines() {
                    out.push(format!("  │ {line}"));
                }
            }
            if let Some(stats) = &entry.stats {
                out.push(format!("  {stats}"));
            }
        }
        out
    }

    /// Set the mode and persist it, so a restart does not silently drop the
    /// person back into Build while they believe they are in Review.
    pub fn set_mode(&mut self, mode: crate::mode::Mode) -> bool {
        self.mode = mode;
        self.config.ui.get_or_insert_default().mode = Some(mode.as_str().to_string());
        self.config.save(&self.config_path).is_ok()
    }

    /// Set the autonomy level and persist it.
    pub fn set_autonomy(&mut self, autonomy: crate::mode::Autonomy) -> bool {
        self.autonomy = autonomy;
        self.config.ui.get_or_insert_default().autonomy = Some(autonomy.as_str().to_string());
        self.config.save(&self.config_path).is_ok()
    }

    /// The present-tense label of the call the turn is waiting on, when there
    /// is one: the status row names the work, not the tool's function. This is
    /// the same producer the folded transcript row uses, so the two can never
    /// describe one call in two tenses.
    pub fn live_tool_label(&self) -> Option<String> {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.live && entry.role == EntryRole::Tool)
            .map(live_call_label)
            .filter(|label| !label.is_empty())
    }

    /// Approximate output tokens for the turn in flight: streamed answer and
    /// reasoning characters divided by four. It is labelled with `~` where it
    /// is shown, because a character count is not a provider token count.
    pub fn live_output_tokens(&self) -> u64 {
        let chars: usize = self
            .entries
            .iter()
            .filter(|entry| {
                entry.at_ms >= self.turn_started_ms
                    && matches!(entry.role, EntryRole::Answer | EntryRole::Thinking)
            })
            .map(|entry| entry.text.chars().count())
            .sum();
        (chars.div_ceil(4)) as u64
    }

    /// A fresh screen.
    pub fn new(name: &str, resumed: bool) -> Self {
        let (provider_test_tx, provider_test_rx) = mpsc::channel();
        let (mcp_token_tx, mcp_token_rx) = mpsc::channel();
        let (models_tx, models_rx) = mpsc::channel();
        let (login_tx, login_rx) = mpsc::channel();
        let (verb_tx, verb_rx) = mpsc::channel();
        let (progress_tx, progress_rx) = mpsc::channel();
        let (team_remote_tx, team_remote_rx) = mpsc::channel();
        Self {
            name: name.to_string(),
            resumed,
            pending_session: None,
            pending_edit: None,
            pending_fork: None,
            pending_prompt: None,
            home: None,
            home_cursor: 0,
            home_visible: false,
            entries: Vec::new(),
            input: String::new(),
            cursor: 0,
            composer_anchor: None,
            input_undo: Vec::new(),
            input_redo: Vec::new(),
            composer_origin: (0, 0),
            composer_usable: 1,
            composer_first_row: 0,
            composer_visible_rows: 1,
            composer_last_click: None,
            composer_word_selected: false,
            attachments: Vec::new(),
            history: Vec::new(),
            history_pos: None,
            draft: String::new(),
            scroll: 0,
            follow: true,
            mouse_row: None,
            context_hit: None,
            transcript_origin_y: 0,
            visual_revision: 0,
            visual_cache: std::cell::RefCell::new(None),
            follow_ups: Vec::new(),
            follow_up_focus: None,
            follow_up_rows: Vec::new(),
            detail_rows: Vec::new(),
            follow_up_line_indices: Vec::new(),
            notification: None,
            selection_anchor: None,
            selection: None,
            selection_anchor_key: None,
            selection_key: None,
            home_selection_anchor: None,
            home_selection: None,
            home_selection_lines: Vec::new(),
            home_selection_origin: (0, 0),
            home_selection_width: 0,
            rail_selection_anchor: None,
            rail_selection: None,
            rail_selection_lines: Vec::new(),
            rail_selection_origin: (0, 0),
            rail_selection_width: 0,
            pending_cd: None,
            cd_picker: None,
            pending_submit: false,
            busy: false,
            stream_answer: None,
            stream_answer_first: None,
            stream_think: None,
            stream_reasoning_boundary: None,
            stream_wave: [0; crate::motion::WAVE_BUCKETS],
            stream_wave_at: 0,
            stream_last_ms: 0,
            turn_started_ms: 0,
            approval: None,
            context: String::new(),
            delegator: None,
            subagents: Vec::new(),
            delegation_root: None,
            focus_agent: None,
            focus_attention: None,
            model: String::new(),
            context_window_used: None,
            context_compaction_used: None,
            context_window_size: None,
            context_window_source: None,
            context_model: String::new(),
            context_provider: String::new(),
            context_window_override_active: false,
            context_discovery_key: None,
            context_window_cache: std::collections::HashMap::new(),
            reasoning_effort: None,
            mode: crate::mode::Mode::default(),
            turn_mode: None,
            autonomy: crate::mode::Autonomy::default(),
            graph_attention: None,
            graph_index: crate::tui::graph_index::GraphIndex::idle(),
            graph_status_rx: None,
            launch_rx: None,
            graph_status: None,
            settings_cache: None,
            verb_row: None,
            root: String::new(),
            launch_root: PathBuf::new(),
            vault: String::new(),
            view_width: 80,
            view_height: 20,
            quit: false,
            ctrl_c_armed: false,
            cancel_turn: false,
            completion: CompletionState::default(),
            mentions: MentionState::default(),
            steer_next: false,
            pending_shell: None,
            pending_consent: None,
            sandbox_notice_shown: false,
            surface: crate::tui::surface::Surface::Chat,
            surface_focus: crate::tui::surface::FocusOwner::Chat,
            surface_back: Vec::new(),
            surface_keymap: crate::tui::keymap::Keymap::new(),
            theme: Theme::Default,
            screen_reader: ScreenReaderMode::Off,
            thinking_view: ThinkingView::Auto,
            tool_cards: true,
            detail_mode: DetailMode::Calm,
            dossier: false,
            screen_width: 80,
            expanded_tools: std::collections::HashSet::new(),
            fold_pos: std::collections::HashMap::new(),
            motion: crate::motion::MotionPolicy::default(),
            transcript_pane: TranscriptPane::new(),
            tasks_pane: TasksPane::new(),
            jobs: Jobs::new(),
            diff_pane: DiffPane::new(),
            pane_layout: 0,
            active_pane: 0,
            overlay_stack: crate::tui::overlays::OverlayStack::new(),
            slash: crate::tui::slash::SlashMenu::new(),
            // Read from the credential store by `tui::run`, not here: a unit
            // test must never open the keyring.
            account: None,
            project: None,
            remote_team: Vec::new(),
            team_fetch_at: None,
            team_remote_tx,
            team_remote_rx,
            login_tx,
            login_rx,
            login_busy: false,
            login_started: None,
            login_prompt: None,
            login_cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            config: crate::Config::default(),
            config_path: std::path::PathBuf::new(),
            ctx: None,
            verb_tx,
            verb_rx,
            progress_tx,
            progress_rx,
            progress_lines: VecDeque::new(),
            progress_hidden: false,
            running_verb: None,
            provider_test_tx,
            provider_test_rx,
            mcp_token_tx,
            mcp_token_rx,
            mcp_token_inflight: false,
            pending_mcp_token: None,
            mint_token_after_login: false,
            models_tx,
            models_rx,
            model_cache: BTreeMap::new(),
            models_inflight: BTreeSet::new(),
            model_request_seq: 0,
            model_latest: BTreeMap::new(),
            back_stack: Vec::new(),
            focus_owner: "chat".to_string(),
            keymap: None,
        }
    }

    /// Seed the transcript from a session file, so a session that is continued
    /// continues the conversation that was actually had.
    ///
    /// The rows land behind the brief rather than on screen: whoever calls this
    /// at startup leaves `home_visible` set, and `esc` is what puts them in
    /// front of the person. Nothing is re-read later, so the transcript and the
    /// file cannot disagree about what was said.
    /// Auto-generated title from this conversation's own prompts.
    ///
    /// Derived from the visible entries so a resumed conversation and a fresh
    /// one name themselves the same way, and generated `chat-N` filenames never
    /// stand in for a title.
    pub fn session_title(&self) -> String {
        crate::session::title_from_prompts(
            self.entries
                .iter()
                .filter(|entry| entry.role == EntryRole::User)
                .map(|entry| entry.text.as_str()),
        )
    }

    pub fn seed(&mut self, session: &Session) {
        self.clear_follow_ups();
        // The Deck is part of the conversation, not the process: a resumed
        // session gets its delegated fleet back with the messages.
        self.subagents = session
            .subagents
            .iter()
            .map(crate::tui::agents::from_record)
            .collect();
        for message in &session.messages {
            let role = match message.role {
                Role::User => EntryRole::User,
                Role::Assistant => EntryRole::Answer,
                Role::System | Role::Tool => EntryRole::Info,
            };
            let mut stats = None;
            let mut text = message.content.clone();
            // A compacted session on disk opens as the same card `/compact`
            // drew when it ran: the header says what happened, the body is the
            // summary markdown, not a generic info row.
            if message.role == Role::System
                && let Some(rest) = message.content.strip_prefix("Compacted summary of ")
            {
                let (head, body) = rest.split_once(":\n\n").unwrap_or((rest, ""));
                let count = head
                    .split_whitespace()
                    .next()
                    .filter(|word| word.chars().all(|ch| ch.is_ascii_digit()))
                    .unwrap_or("past");
                stats = Some(format!("{count} messages summarised"));
                text = body.trim().to_string();
            }
            let role = if message.role == Role::System
                && message.content.starts_with("Compacted summary of ")
            {
                EntryRole::Compaction
            } else {
                role
            };
            self.entries.push(Entry {
                role,
                text,
                at_ms: message.at_ms,
                live: false,
                expanded: false,
                group_expanded: false,
                group_touched: false,
                agent_failed: false,
                agent_run_id: None,
                duration_ms: None,
                stats,
                turn_detail: None,
                tool_call_id: None,
                tool_detail: None,
                tool_name: None,
                card: None,
                follow_ups: Vec::new(),
            });
        }
        self.touch_visual();
        self.follow = true;
    }

    /// Record the two paths the header shows.
    pub fn set_paths(&mut self, root: String, vault: String) {
        self.root = root;
        self.vault = vault;
    }

    /// Fold one delegated-child event into both views: the Deck's roster and
    /// the chat transcript. The delegate tool row becomes the live child row
    /// in place, so one delegation reads as one calm block that runs, then
    /// settles with its stats instead of leaving a tool row and a report row
    /// side by side.
    pub fn apply_subagent(&mut self, event: crate::provider::SubagentEvent, session_id: &str) {
        use crate::provider::SubagentKind;
        use crate::tui::agents::{AgentStatus, ChildInfo};

        let detail = event
            .detail
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        let now = crate::session::now_ms();
        let started_at = if event.at_ms > 0 { event.at_ms } else { now };
        let known = self
            .subagents
            .iter()
            .position(|child| child.agent_id == event.run_id);
        let tracked = self.entries.iter().position(|entry| {
            entry.role == EntryRole::Agent
                && entry.agent_run_id.as_deref() == Some(event.run_id.as_str())
        });
        match event.kind {
            SubagentKind::Started => {
                if known.is_none() {
                    self.subagents.push(ChildInfo {
                        agent_id: event.run_id.clone(),
                        parent_id: None,
                        root_id: None,
                        session_id: Some(session_id.to_string()),
                        role: event.name.clone(),
                        task: event.task.clone(),
                        status: AgentStatus::Running,
                        spawn_seq: self.subagents.len() as u64 + 1,
                        depth: 1,
                        model: (!self.model.is_empty()).then(|| self.model.clone()),
                        worktree: None,
                        unread: true,
                        remote: true,
                        activity: vec![format!("delegated: {}", event.task)],
                        usage: event.usage,
                        started_ms: Some(started_at),
                        finished_ms: None,
                        current: Some("delegated".to_string()),
                    });
                }
                let target = tracked.or_else(|| {
                    self.entries.iter().rposition(|entry| {
                        entry.role == EntryRole::Tool
                            && entry.tool_name.as_deref() == Some("delegate")
                            && entry.tool_call_id.is_some()
                    })
                });
                match target {
                    Some(index) => {
                        if let Some(entry) = self.entries.get_mut(index) {
                            entry.role = EntryRole::Agent;
                            entry.live = true;
                            entry.agent_failed = false;
                            entry.agent_run_id = Some(event.run_id.clone());
                            entry.text = event.task.clone();
                            entry.tool_call_id = None;
                            entry.tool_name = Some(event.name.clone());
                            entry.tool_detail = None;
                            entry.card = None;
                            entry.at_ms = started_at;
                            entry.duration_ms = None;
                            entry.stats = None;
                            entry.expanded = false;
                        }
                    }
                    None => {
                        self.push(EntryRole::Agent, event.task.clone());
                        if let Some(entry) = self.entries.last_mut() {
                            entry.live = true;
                            entry.agent_failed = false;
                            entry.agent_run_id = Some(event.run_id.clone());
                            entry.at_ms = started_at;
                            entry.tool_name = Some(event.name.clone());
                            entry.tool_detail = None;
                        }
                    }
                }
                self.touch_visual();
            }
            SubagentKind::Progress => {
                if let Some(child) = known.and_then(|index| self.subagents.get_mut(index)) {
                    child.status = AgentStatus::Running;
                    if !detail.is_empty() {
                        child.current = Some(detail.clone());
                        child.activity.push(detail.clone());
                    }
                }
                if let Some(entry) = tracked.and_then(|index| self.entries.get_mut(index)) {
                    entry.live = true;
                    if !detail.is_empty() {
                        entry.tool_detail = Some(detail);
                    }
                }
                self.touch_visual();
            }
            SubagentKind::Returned | SubagentKind::Failed => {
                let failed = event.kind == SubagentKind::Failed;
                let (status, label) = if failed {
                    (AgentStatus::Failed, "failed")
                } else {
                    (AgentStatus::Done, "returned")
                };
                if let Some(child) = known.and_then(|index| self.subagents.get_mut(index)) {
                    child.status = status;
                    child.usage = event.usage;
                    child.finished_ms = Some(started_at);
                    child.current = None;
                    child.activity.push(format!("{label}: {detail}"));
                }
                let finished_at = started_at;
                let start_ms = tracked
                    .and_then(|index| self.entries.get(index))
                    .map(|entry| entry.at_ms)
                    .or_else(|| {
                        known
                            .and_then(|index| self.subagents.get(index))
                            .and_then(|child| child.started_ms)
                    });
                let duration = start_ms
                    .map(|start| finished_at.saturating_sub(start).max(0))
                    .unwrap_or(0);
                let stats = format_agent_stats(duration, event.usage);
                let target = tracked.or_else(|| {
                    self.entries.iter().rposition(|entry| {
                        entry.role == EntryRole::Agent && entry.live && entry.agent_run_id.is_none()
                    })
                });
                match target {
                    Some(index) => {
                        if let Some(entry) = self.entries.get_mut(index) {
                            entry.live = false;
                            entry.agent_failed = failed;
                            entry.agent_run_id = Some(event.run_id.clone());
                            entry.duration_ms = Some(duration);
                            entry.stats = Some(stats);
                            entry.text = event.task.clone();
                            entry.tool_name = Some(event.name.clone());
                            if !detail.is_empty() {
                                entry.tool_detail = Some(detail);
                            }
                        }
                    }
                    None => {
                        self.push(EntryRole::Agent, event.task.clone());
                        if let Some(entry) = self.entries.last_mut() {
                            entry.live = false;
                            entry.agent_failed = failed;
                            entry.agent_run_id = Some(event.run_id.clone());
                            entry.at_ms = finished_at.saturating_sub(duration);
                            entry.duration_ms = Some(duration);
                            entry.stats = Some(stats);
                            entry.tool_name = Some(event.name.clone());
                            if !detail.is_empty() {
                                entry.tool_detail = Some(detail);
                            }
                        }
                    }
                }
                self.touch_visual();
            }
        }
    }

    /// Whether a settled delegation or compaction row is still playing its
    /// brief finish shimmer, so the frame clock keeps ticking for it.
    pub(crate) fn finish_pulse_active(entry: &Entry) -> bool {
        if !matches!(entry.role, EntryRole::Agent | EntryRole::Compaction) || entry.live {
            return false;
        }
        let Some(duration) = entry.duration_ms else {
            return false;
        };
        let finished = entry.at_ms.saturating_add(duration);
        let since = crate::session::now_ms().saturating_sub(finished);
        (0..=crate::motion::AGENT_FINISH_ANIMATION.as_millis() as i64).contains(&since)
    }

    /// Write the live fleet back into the session before it is saved. This is
    /// the only bridge between the Deck's mirror and the file a resume reads.
    pub fn sync_subagents(&mut self, session: &mut Session) {
        session.subagents = self
            .subagents
            .iter()
            .map(crate::tui::agents::to_record)
            .collect();
    }

    /// The turn ended. A child that never reported cannot keep claiming to be
    /// running: the Deck says it was cut off with the turn rather than showing
    /// a live spinner forever.
    pub fn settle_subagents(&mut self) {
        let now = crate::session::now_ms();
        for child in &mut self.subagents {
            if child.remote && child.status == crate::tui::agents::AgentStatus::Running {
                child.status = crate::tui::agents::AgentStatus::Killed;
                child.finished_ms.get_or_insert(now);
                child
                    .activity
                    .push("turn ended before this child reported".to_string());
            }
        }
        for entry in &mut self.entries {
            if entry.role == EntryRole::Agent && entry.live {
                let duration = now.saturating_sub(entry.at_ms).max(0);
                entry.live = false;
                entry.agent_failed = true;
                entry.duration_ms = Some(duration);
                entry.stats = Some(format_agent_stats(duration, None));
            }
        }
        self.touch_visual();
    }

    /// Append one entry and snap the view to it.
    ///
    /// The first entry is also what takes the brief off screen: a welcome that
    /// stayed at the top of a long conversation would only push the answer
    /// down. `/home` brings it back, which is why it is a flag and not a
    /// consequence of the transcript being empty.
    pub fn push(&mut self, role: EntryRole, text: impl Into<String>) {
        let text: String = text.into();
        // `/evidence` writes a readable header as its first line. Lift the
        // subject out and open the five-page overlay, but keep the whole text:
        // the transcript and the session file must show the same honest header.
        // This detects an answer shape, never a second command list — the verb
        // and its single registry row remain the only definitions.
        if role == EntryRole::Answer
            && let Some(rest) = text.strip_prefix(crate::tui::commands::evidence::ENVELOPE_MARKER)
            && let Some((subject, _)) =
                rest.split_once(crate::tui::commands::evidence::HEADER_SUFFIX)
        {
            let subject = subject.to_string();
            crate::tui::overlays::present(
                self,
                Box::new(crate::tui::overlays::EvidenceOverlay::with_subject(subject)),
            );
        }
        self.entries.push(Entry {
            role,
            text,
            // The same clock the session file records against, so a resumed
            // transcript and a live one put the same kind of stamp on a row.
            at_ms: crate::session::now_ms(),
            live: false,
            expanded: false,
            group_expanded: false,
            group_touched: false,
            agent_failed: false,
            agent_run_id: None,
            duration_ms: None,
            stats: None,
            turn_detail: None,
            tool_call_id: None,
            tool_detail: None,
            tool_name: None,
            card: None,
            follow_ups: Vec::new(),
        });
        self.home_visible = false;
        self.home_reset_cursor();
        self.touch_visual();
        // The person's own turn is an explicit request to look at it, so it
        // snaps the view. Work the agent does afterwards (a tool row, a card,
        // an info notice) must not yank someone who scrolled up to read — that
        // is what `follow` is for.
        if role == EntryRole::User {
            self.follow = true;
        }
    }

    /// One streamed text piece: appended to the turn's live answer entry,
    /// which is created on the first piece and marked live until the turn
    /// finishes. Coalescing here means the entry count never grows with the
    /// token count.
    pub fn append_stream_delta(&mut self, piece: &str) {
        let index = match self.stream_answer {
            Some(index) if index < self.entries.len() => index,
            _ => {
                self.entries.push(Entry {
                    role: EntryRole::Answer,
                    text: String::new(),
                    at_ms: crate::session::now_ms(),
                    live: true,
                    expanded: false,
                    group_expanded: false,
                    group_touched: false,
                    agent_failed: false,
                    agent_run_id: None,
                    duration_ms: None,
                    stats: None,
                    turn_detail: None,
                    tool_call_id: None,
                    tool_detail: None,
                    tool_name: None,
                    card: None,
                    follow_ups: Vec::new(),
                });
                let index = self.entries.len() - 1;
                self.stream_answer = Some(index);
                if self.stream_answer_first.is_none() {
                    self.stream_answer_first = Some(index);
                }
                index
            }
        };
        if let Some(entry) = self.entries.get_mut(index) {
            entry.text.push_str(piece);
        }
        self.touch_visual();
        self.note_stream(piece.chars().count());
        // Deliberately no `follow = true` here: a token is not a request to
        // look at it. Forcing the view back to the bottom on every delta
        // yanked the viewport out from under anyone who had scrolled up to
        // read — the stream fought the reader, and the reader lost.
        self.home_visible = false;
    }

    /// One streamed reasoning piece: the turn's thinking block. It starts
    /// collapsed — the header plus a three-line tail — because a reasoning
    /// block that is fully expanded while it streams pushes the answer off
    /// the screen, and every agent's users have asked for the smaller one.
    /// `ctrl-r` opens the full reasoning block.
    pub fn append_reasoning_delta(&mut self, piece: &str) {
        let index = match self.stream_think {
            Some(index) if index < self.entries.len() => index,
            _ => {
                let entry = Entry {
                    role: EntryRole::Thinking,
                    text: String::new(),
                    at_ms: crate::session::now_ms(),
                    live: true,
                    expanded: false,
                    group_expanded: false,
                    group_touched: false,
                    agent_failed: false,
                    agent_run_id: None,
                    duration_ms: None,
                    stats: None,
                    turn_detail: None,
                    tool_call_id: None,
                    tool_detail: None,
                    tool_name: None,
                    card: None,
                    follow_ups: Vec::new(),
                };
                // If reasoning arrives after its answer delta, put it before
                // that phase's answer. Before the first tool this is the first
                // answer segment; after a tool it is the current segment, so a
                // later reasoning phase cannot jump above earlier work.
                let anchor = if let Some(boundary) = self.stream_reasoning_boundary {
                    self.stream_answer.filter(|answer| *answer >= boundary)
                } else {
                    self.stream_answer_first
                };
                let index = if let Some(anchor) = anchor.filter(|i| *i < self.entries.len()) {
                    self.entries.insert(anchor, entry);
                    for position in [&mut self.stream_answer, &mut self.stream_answer_first]
                        .into_iter()
                        .flatten()
                    {
                        if *position >= anchor {
                            *position += 1;
                        }
                    }
                    anchor
                } else {
                    self.entries.push(entry);
                    self.entries.len() - 1
                };
                self.stream_think = Some(index);
                index
            }
        };
        if let Some(entry) = self.entries.get_mut(index) {
            entry.text.push_str(piece);
        }
        self.touch_visual();
        self.note_stream(piece.chars().count());
    }

    /// Record arrival for the waveform and the stall read.
    ///
    /// Buckets are half a second wide: fast enough to show a burst, slow
    /// enough that the waveform reads as cadence instead of as a flicker. A
    /// gap longer than the window empties it, which is the honest picture of
    /// a model that has stopped producing.
    fn note_stream(&mut self, chars: usize) {
        let now = crate::session::now_ms();
        if self.stream_wave_at == 0 {
            self.stream_wave_at = now;
        }
        let step = bucket_ms();
        let missed = ((now - self.stream_wave_at) / step).clamp(0, self.stream_wave.len() as i64);
        for _ in 0..missed {
            self.stream_wave.rotate_left(1);
            self.stream_wave[self.stream_wave.len() - 1] = 0;
            self.stream_wave_at += step;
        }
        let last = self.stream_wave.len() - 1;
        self.stream_wave[last] =
            self.stream_wave[last].saturating_add(chars.min(u32::MAX as usize) as u32);
        self.stream_last_ms = now;
    }

    /// The waveform for the live output, shifted to the present so a paused
    /// stream visibly decays instead of freezing on its last frame.
    pub fn live_wave(&self) -> String {
        if self.stream_wave_at == 0 {
            return String::new();
        }
        let now = crate::session::now_ms();
        let step = bucket_ms();
        let since = (now - self.stream_wave_at).max(0);
        let gap = (since / step).clamp(0, self.stream_wave.len() as i64);
        let mut shifted = self.stream_wave;
        for _ in 0..gap {
            shifted.rotate_left(1);
            let last = shifted.len() - 1;
            shifted[last] = 0;
        }
        // The bucket the clock is inside has already begun to age: decay is
        // continuous, so the bar falls between frames instead of stepping down
        // only when the next bucket opens.
        let newest_age = std::time::Duration::from_millis(since.rem_euclid(step) as u64);
        crate::motion::waveform_aged(&shifted, newest_age, self.motion.enabled)
    }

    /// The model has gone quiet mid-turn, long enough that "still working"
    /// would be a guess. The status row says what is actually true instead of
    /// letting a spinner imply progress that is not happening.
    pub fn stream_stalled(&self) -> bool {
        self.stream_last_ms != 0
            && (self.stream_answer.is_some() || self.stream_think.is_some())
            && crate::session::now_ms().saturating_sub(self.stream_last_ms) >= STALL_AFTER_MS
    }

    /// Whether anything on screen is moving, so the run loop can poll at the
    /// frame cadence instead of the idle one.
    pub fn animating(&self) -> bool {
        self.busy
            || self.graph_index.live().is_some()
            || self.running_verb.is_some()
            || self.entries.iter().any(Self::finish_pulse_active)
    }

    /// Whether an entry has a detail body the transcript can open.
    fn is_detail(entry: &Entry) -> bool {
        entry.role == EntryRole::Thinking
            || (entry.tool_call_id.is_some()
                && entry.tool_detail.is_some()
                && matches!(
                    entry.role,
                    EntryRole::Tool
                        | EntryRole::ToolDone
                        | EntryRole::ToolFailed
                        | EntryRole::ToolInterrupted
                ))
    }

    /// Tool rows that belong to a turn's Work summary.
    pub fn is_work_role(role: EntryRole) -> bool {
        matches!(
            role,
            EntryRole::Tool
                | EntryRole::ToolDone
                | EntryRole::ToolFailed
                | EntryRole::ToolInterrupted
        )
    }

    /// The half-open entry range of the turn containing `index`.
    ///
    /// A turn starts at a user prompt and runs to the next prompt. Entries
    /// before the first prompt share the opening range, which keeps ad-hoc
    /// transcripts and resumed sessions grouped without inventing a user row.
    fn turn_range(&self, index: usize) -> (usize, usize) {
        let len = self.entries.len();
        if len == 0 {
            return (0, 0);
        }
        let index = index.min(len - 1);
        let start = self.entries[..=index]
            .iter()
            .rposition(|entry| entry.role == EntryRole::User)
            .unwrap_or(0);
        let skip = usize::from(self.entries[start].role == EntryRole::User);
        let end = self.entries[start..]
            .iter()
            .enumerate()
            .skip(skip)
            .find(|(_, entry)| entry.role == EntryRole::User)
            .map(|(offset, _)| start + offset)
            .unwrap_or(len);
        (start, end)
    }

    /// Every entry of one group kind in the turn that contains `index`, in
    /// chronological order. Grouping by turn rather than by adjacency is what
    /// folds interleaved reasoning and tool calls into one summary each.
    fn turn_group_indices(&self, index: usize, kind: TurnGroupKind) -> Vec<usize> {
        let (start, end) = self.turn_range(index);
        (start..end)
            .filter(|&i| {
                let entry = &self.entries[i];
                match kind {
                    TurnGroupKind::Thinking => entry.role == EntryRole::Thinking,
                    TurnGroupKind::Work => Self::is_work_role(entry.role),
                }
            })
            .collect()
    }

    fn thinking_group_open(&self, first: usize) -> bool {
        self.entries.get(first).is_some_and(|entry| entry.expanded)
    }

    fn work_group_open(&self, first: usize) -> bool {
        self.entries
            .get(first)
            .is_some_and(|entry| entry.group_expanded)
    }

    /// Open or fold every reasoning phase in the turn containing `index`.
    pub fn toggle_thinking_group(&mut self, index: usize) {
        let indices = self.turn_group_indices(index, TurnGroupKind::Thinking);
        let Some(&first) = indices.first() else {
            return;
        };
        let open = self.entries[first].expanded;
        for entry_index in indices {
            if let Some(entry) = self.entries.get_mut(entry_index) {
                entry.expanded = !open;
            }
        }
        self.touch_visual();
    }

    /// Open or fold every tool call in the turn containing `index`.
    pub fn toggle_work_group(&mut self, index: usize) {
        let indices = self.turn_group_indices(index, TurnGroupKind::Work);
        let Some(&first) = indices.first() else {
            return;
        };
        let open = self.entries[first].group_expanded;
        for entry_index in indices {
            if let Some(entry) = self.entries.get_mut(entry_index) {
                entry.group_expanded = !open;
                entry.group_touched = true;
            }
        }
        self.touch_visual();
    }

    /// A finished edit or write is the point of the turn, so open its Work
    /// group instead of hiding the diff behind the summary. A manual collapse
    /// in the same turn sets `group_touched` and wins over this default.
    fn open_work_group_for_edit(&mut self, index: usize) {
        if !self.tool_cards {
            return;
        }
        let indices = self.turn_group_indices(index, TurnGroupKind::Work);
        let Some(&first) = indices.first() else {
            return;
        };
        if self
            .entries
            .get(first)
            .is_some_and(|entry| entry.group_touched)
        {
            return;
        }
        for entry_index in indices {
            if let Some(entry) = self.entries.get_mut(entry_index) {
                entry.group_expanded = true;
            }
        }
    }

    /// Activate a click target recorded by the drawer.
    pub fn activate_detail_target(&mut self, target: DetailTarget) -> bool {
        if self.detail_mode == DetailMode::Focus {
            match target {
                DetailTarget::ThinkingGroup(index) => {
                    self.detail_mode = DetailMode::Calm;
                    for entry_index in self.turn_group_indices(index, TurnGroupKind::Thinking) {
                        if let Some(entry) = self.entries.get_mut(entry_index) {
                            entry.expanded = true;
                        }
                    }
                    self.touch_visual();
                    return true;
                }
                DetailTarget::WorkGroup(index) => {
                    self.detail_mode = DetailMode::Calm;
                    for entry_index in self.turn_group_indices(index, TurnGroupKind::Work) {
                        if let Some(entry) = self.entries.get_mut(entry_index) {
                            entry.group_expanded = true;
                            entry.group_touched = true;
                        }
                    }
                    self.touch_visual();
                    return true;
                }
                _ => {}
            }
        }
        match target {
            DetailTarget::Entry(index) => self.toggle_detail(index),
            DetailTarget::ThinkingGroup(index) => {
                self.toggle_thinking_group(index);
                true
            }
            DetailTarget::WorkGroup(index) => {
                self.toggle_work_group(index);
                true
            }
            DetailTarget::Evidence(index) => {
                let subject = self.turn_subject(index);
                let detail = self
                    .entries
                    .get(index)
                    .and_then(|entry| entry.turn_detail.clone());
                crate::tui::overlays::present(
                    self,
                    Box::new(
                        crate::tui::overlays::EvidenceOverlay::with_subject(subject)
                            .with_turn_detail(detail),
                    ),
                );
                true
            }
        }
    }

    /// A plain-language subject for the receipt footer: the turn's prompt,
    /// clipped to one line, or `session` when the transcript has no prompt.
    fn turn_subject(&self, index: usize) -> String {
        let (start, end) = self.turn_range(index);
        let prompt = self.entries[start..end]
            .iter()
            .find(|entry| entry.role == EntryRole::User)
            .map(|entry| entry.text.trim())
            .filter(|text| !text.is_empty())
            .or_else(|| {
                self.entries.iter().rev().find_map(|entry| {
                    (entry.role == EntryRole::User && !entry.text.trim().is_empty())
                        .then_some(entry.text.trim())
                })
            });
        match prompt {
            Some(text) => clip_plain(text.lines().next().unwrap_or(text), 64),
            None => "session".to_string(),
        }
    }

    /// Expand or collapse one row, addressed by its transcript index. This is
    /// what a click on a historical header uses; `toggle_thinking` is only the
    /// keyboard shortcut for the newest one.
    pub fn toggle_detail(&mut self, index: usize) -> bool {
        let Some(role) = self.entries.get(index).map(|entry| entry.role) else {
            return false;
        };
        if role == EntryRole::Thinking {
            self.toggle_thinking_group(index);
            return true;
        }
        if role == EntryRole::Compaction {
            if let Some(entry) = self.entries.get_mut(index) {
                entry.expanded = !entry.expanded;
            }
            self.touch_visual();
            return true;
        }
        if role == EntryRole::Agent {
            if let Some(entry) = self.entries.get_mut(index) {
                entry.expanded = !entry.expanded;
            }
            self.touch_visual();
            return true;
        }
        if Self::is_work_role(role) {
            let group = self.turn_group_indices(index, TurnGroupKind::Work);
            let Some(&first) = group.first() else {
                return false;
            };
            // A collapsed turn summary opens the whole group first; once it
            // is open, a click on a row opens that row's own detail/card.
            if !self.entries[first].group_expanded {
                self.toggle_work_group(first);
                return true;
            }
            if self.tool_cards
                && self
                    .entries
                    .get(index)
                    .is_some_and(|entry| entry.card.is_some())
            {
                self.toggle_tool_card(index);
                return true;
            }
            let Some(entry) = self
                .entries
                .get_mut(index)
                .filter(|entry| Self::is_detail(entry))
            else {
                return true;
            };
            entry.expanded = !entry.expanded;
            self.touch_visual();
            return true;
        }
        false
    }

    /// Flip one tool card's opened state. Membership in `expanded_tools`
    /// is the state; there is no second flag on the entry to disagree.
    pub fn toggle_tool_card(&mut self, index: usize) {
        if !self.expanded_tools.remove(&index) {
            self.expanded_tools.insert(index);
        }
        self.touch_visual();
    }

    /// The newest entry carrying a tool card, finished or not.
    pub fn last_tool_card_index(&self) -> Option<usize> {
        self.entries.iter().rposition(|entry| entry.card.is_some())
    }

    /// Open or fold the newest tool card. This is the `o` key on an empty
    /// prompt (`ctrl-o` attaches a file by path, so it cannot be this).
    /// Returns whether a card answered.
    pub fn toggle_latest_tool_card(&mut self) -> bool {
        let card = self.last_tool_card_index();
        let compaction = self
            .entries
            .iter()
            .rposition(|entry| entry.role == EntryRole::Compaction && !entry.live);
        match (card, compaction) {
            (Some(card), Some(compaction)) if compaction > card => {
                if let Some(entry) = self.entries.get_mut(compaction) {
                    entry.expanded = !entry.expanded;
                }
                self.touch_visual();
                true
            }
            (Some(card), _) => {
                self.toggle_tool_card(card);
                true
            }
            (None, Some(compaction)) => {
                if let Some(entry) = self.entries.get_mut(compaction) {
                    entry.expanded = !entry.expanded;
                }
                self.touch_visual();
                true
            }
            (None, None) => false,
        }
    }

    /// Scrub the newest edit card's Time-Fold by `delta` (←/→ on an empty
    /// prompt), clamped to 0.0..=1.0. Returns whether an edit card
    /// answered; with none standing, the arrows keep their cursor meaning.
    pub fn adjust_latest_edit_fold(&mut self, delta: f32) -> bool {
        let Some(index) = self
            .entries
            .iter()
            .rposition(|entry| matches!(entry.card, Some(ToolCard::Edit { .. })))
        else {
            return false;
        };
        let fold = self.fold_pos.get(&index).copied().unwrap_or(1.0);
        self.fold_pos.insert(index, (fold + delta).clamp(0.0, 1.0));
        self.touch_visual();
        true
    }

    /// Expand or collapse the newest reasoning block or tool detail.
    pub fn toggle_thinking(&mut self) {
        let index = self
            .entries
            .iter()
            .rposition(|entry| entry.role == EntryRole::Thinking)
            .or_else(|| self.entries.iter().rposition(Self::is_detail));
        if let Some(index) = index {
            self.toggle_detail(index);
        }
    }

    /// Expand every detail in the transcript, or collapse them all when at
    /// least one is already open. This is the keyboard path to history that
    /// the newest-row shortcut cannot reach.
    pub fn toggle_all_details(&mut self) {
        let open = self
            .entries
            .iter()
            .any(|entry| entry.expanded || entry.group_expanded);
        let mut changed = false;
        for entry in &mut self.entries {
            if entry.role == EntryRole::Thinking
                || Self::is_detail(entry)
                || Self::is_work_role(entry.role)
                || entry.card.is_some()
            {
                entry.expanded = !open;
                entry.group_expanded = !open;
                if Self::is_work_role(entry.role) {
                    entry.group_touched = true;
                }
                changed = true;
            }
        }
        if changed {
            self.touch_visual();
        }
    }

    /// Reasoning has stopped. Freeze its real duration and stop the live tail;
    /// a header that says “Thought for 4s” must not read the clock again on
    /// every later frame.
    ///
    /// It deliberately does **not** clear `expanded`. The block is born
    /// collapsed, so the default needs no enforcement — and forcing it here
    /// meant a person who opened the reasoning mid-turn had it slammed shut by
    /// the next token. A default that fights the one gesture meant to override
    /// it is not a default, it is a bug.
    pub fn finish_reasoning(&mut self) {
        if let Some(index) = self.stream_think
            && let Some(entry) = self.entries.get_mut(index)
        {
            if entry.live && entry.duration_ms.is_none() {
                entry.duration_ms = Some(crate::session::now_ms().saturating_sub(entry.at_ms));
            }
            entry.live = false;
            self.touch_visual();
        }
    }

    /// When the answer begins, the thinking that produced it tucks away: one
    /// row until the person asks for it. Called once per answer segment, not
    /// once per token.
    pub fn collapse_thinking(&mut self) {
        self.finish_reasoning();
    }

    /// Leave the reasoning of this turn open.
    ///
    /// A turn that ended without an answer — failed, stopped, cancelled — has
    /// no artifact to explain it, and the reasoning is then the only record of
    /// what the model was doing. Collapsing it would hide the one piece of
    /// evidence the person needs, which is exactly where an auditable agent
    /// differs from a chat window.
    pub fn reveal_reasoning(&mut self) {
        let from = self.turn_started_ms;
        if let Some(index) = self
            .entries
            .iter()
            .rposition(|entry| entry.role == EntryRole::Thinking && entry.at_ms >= from)
        {
            let indices = self.turn_group_indices(index, TurnGroupKind::Thinking);
            for entry_index in indices {
                if let Some(entry) = self.entries.get_mut(entry_index) {
                    entry.expanded = true;
                }
            }
            self.touch_visual();
        }
    }

    /// End the turn's streaming: the live answer and thinking entries stop
    /// carrying the caret, and the next turn starts without them.
    pub fn finish_stream(&mut self) {
        if let Some(index) = self.stream_answer
            && let Some(entry) = self.entries.get_mut(index)
        {
            entry.live = false;
        }
        self.collapse_thinking();
        // A turn can open several reasoning phases around its tool calls, and
        // only the last one is `stream_think`. Settle every thinking row this
        // turn opened so none keeps a live duration ticking after the stream
        // ended — including a stream that ended without an answer.
        let now = crate::session::now_ms();
        for entry in self.entries.iter_mut() {
            if entry.at_ms >= self.turn_started_ms {
                if entry.role == EntryRole::Thinking && entry.live && entry.duration_ms.is_none() {
                    entry.duration_ms = Some(now.saturating_sub(entry.at_ms).max(0));
                }
                // Every live flag from this turn ends here, whatever role
                // carried it, so no entry can keep ticking or drawing a
                // streaming marker after the turn is over.
                entry.live = false;
            }
        }
        self.stream_answer = None;
        self.stream_answer_first = None;
        self.stream_think = None;
        self.stream_reasoning_boundary = None;
        self.stream_wave = [0; crate::motion::WAVE_BUCKETS];
        self.stream_wave_at = 0;
        self.stream_last_ms = 0;
        self.touch_visual();
        // A failed turn keeps every word of its reasoning in the entry. It is
        // no longer spilled raw under a still-live header: the compact settled
        // header is clickable, and ctrl-r / the detail path opens the block.
        // Nothing is deleted, so the turn remains auditable.
    }

    /// Attach concrete follow-ups to a finished answer, stamped to this entry.
    ///
    /// `None` clears them: a new turn, a session switch, an error or a `/clear`
    /// all make the previous offers stale. The stamp is the entry index, so a
    /// late result can only land on the answer it was derived from — if that
    /// entry moved or was removed, the buttons are gone.
    pub fn set_follow_ups(&mut self, entry: Option<usize>, items: Vec<FollowUp>) {
        self.follow_ups = match entry.filter(|index| *index < self.entries.len()) {
            Some(index) if !items.is_empty() => vec![(index, items)],
            _ => Vec::new(),
        };
        self.follow_up_focus = None;
        self.touch_visual();
    }

    /// Drop all follow-ups. Called whenever the answer they belonged to stops
    /// being the current answer, so nothing stale survives a context change.
    pub fn clear_follow_ups(&mut self) {
        self.follow_ups.clear();
        self.follow_up_focus = None;
        self.follow_up_rows.clear();
        self.touch_visual();
    }

    /// True while a new turn is being composed: any draft is kept, but offers
    /// from the previous answer must not hijack a line the person started.
    pub fn follow_ups_visible(&self) -> bool {
        !self.follow_ups.is_empty()
            && !self.busy
            && self.input.is_empty()
            && !self.slash.is_open()
            && !self.mentions.is_open()
            && self.approval.is_none()
            && self.pending_shell.is_none()
            && self.pending_consent.is_none()
    }

    /// Fill the composer with a follow-up prompt as an editable draft.
    ///
    /// No submit: the person presses Enter when they are ready. Reaching here
    /// by click or key never sends on their behalf. The draft is recorded in
    /// history so Up still walks exactly what was offered, and the buttons are
    /// dismissed because the question they answer is now on the line.
    /// Choose a follow-up button. A suggestion fills an editable draft; a
    /// clarification option is a complete answer, so it is sent the way a typed
    /// line is sent and the person never has to type it out.
    pub fn activate_follow_up(&mut self, index: usize) -> bool {
        let Some(item) = self
            .follow_ups
            .first()
            .and_then(|(_, items)| items.get(index))
            .cloned()
        else {
            return false;
        };
        self.fill_follow_up(item.prompt.clone());
        if item.submit {
            self.pending_submit = true;
        }
        true
    }

    pub fn fill_follow_up(&mut self, prompt: String) {
        self.input = prompt;
        self.cursor = self.input.chars().count();
        self.clear_follow_ups();
        self.sync_slash();
    }

    /// Copy the prompt of the follow-up currently focused by the keyboard.
    pub fn focused_follow_up(&self) -> Option<String> {
        let index = self.follow_up_focus?;
        self.follow_ups
            .first()
            .and_then(|(_, items)| items.get(index))
            .map(|item| item.prompt.clone())
    }

    /// Move the keyboard focus among visible follow-up buttons.
    pub fn focus_follow_up_relative(&mut self, delta: isize) {
        let len = self
            .follow_ups
            .first()
            .map(|(_, items)| items.len())
            .unwrap_or(0);
        if len == 0 {
            return;
        }
        // With no focus yet, Down enters at the first button and Up wraps to
        // the last. Both are reversible with the opposite key.
        let current = self
            .follow_up_focus
            .map(|i| i as isize)
            .unwrap_or(if delta > 0 { -1 } else { 0 });
        let next = (current + delta).rem_euclid(len as isize) as usize;
        self.follow_up_focus = Some(next);
        self.touch_visual();
    }

    /// Append a child's card to the parent timeline: the delegation row a person
    /// sees where the work happened, not only in the deck.
    pub fn push_card(&mut self, card: &crate::tui::agents::cards::AgentCard) {
        self.push(EntryRole::Info, card.text());
    }

    /// Append a tool call that is running, and mark the app busy in one place.
    ///
    /// The row is rewritten by [`App::resolve_tools`] when the round lands,
    /// which is what makes a turn look like a live record instead of a scroll
    /// of past tense.
    pub fn push_tool(&mut self, text: impl Into<String>) {
        // The answer pauses while a tool runs. Closing its segment here means
        // the next text opens a fresh entry *below* the tool rows, so the
        // timeline reads in the order it happened; appending into the open
        // segment instead grew new tokens above the tools, where following
        // eyes never saw them.
        if let Some(index) = self.stream_answer.take()
            && let Some(entry) = self.entries.get_mut(index)
        {
            entry.live = false;
        }
        // A tool ends the current reasoning phase. Any provider reasoning
        // that follows gets its own block after this tool in transcript order.
        self.collapse_thinking();
        self.stream_think = None;
        self.push(EntryRole::Tool, text);
        self.stream_reasoning_boundary = Some(self.entries.len());
        // A running row is live: it carries its elapsed time until the round
        // lands, so a turn that works is a turn that reports its own pace.
        if let Some(entry) = self.entries.last_mut() {
            entry.live = true;
        }
    }

    /// Mark every running tool row at or after `from` as finished.
    ///
    /// Index-based rather than text-based: two calls to the same tool with the
    /// same argument are two rows, and only the ones this turn opened may
    /// change.
    pub fn resolve_tools(&mut self, from: usize) {
        for entry in self.entries.iter_mut().skip(from) {
            if entry.role == EntryRole::Tool {
                entry.role = EntryRole::ToolInterrupted;
                entry.text.push_str(" · interrupted (result not observed)");
                entry.live = false;
                // No outcome landed, so no card: a claim whose result was
                // never observed is not evidence, and the renderer only
                // draws cards on finished rows in any case.
                entry.card = None;
            }
        }
        self.touch_visual();
    }

    /// Start one provider-identified call. Duplicate starts do not create a
    /// second row; an empty ID belongs to an older event producer and is not
    /// safe to correlate.
    pub fn start_tool_call(&mut self, call_id: &str, name: &str) {
        if call_id.is_empty()
            || self
                .entries
                .iter()
                .any(|entry| entry.tool_call_id.as_deref() == Some(call_id))
        {
            return;
        }
        self.push_tool(name.to_string());
        if let Some(entry) = self.entries.last_mut() {
            entry.tool_call_id = Some(call_id.to_string());
            entry.tool_name = Some(name.to_string());
            self.touch_visual();
        }
    }

    /// Name the call's target once its input arrives. Providers stream the
    /// arguments after the start event; until then the row is the bare name.
    pub fn append_tool_input(&mut self, call_id: &str, delta: &str) {
        let Some(entry) = self.entries.iter_mut().find(|entry| {
            entry.tool_call_id.as_deref() == Some(call_id) && entry.role == EntryRole::Tool
        }) else {
            return;
        };
        let Some(name) = entry.tool_name.clone() else {
            return;
        };
        let Ok(input) = serde_json::from_str::<serde_json::Value>(delta) else {
            return;
        };
        entry.text = tool_label(&name, &input);
        // The validated arguments are on screen exactly once — here — so
        // the card payload is taken now, while `path`/`old`/`new` still
        // exist as fields rather than as a clipped label.
        let at_ms = entry.at_ms;
        entry.card = tool_card_from_input(&name, &input, at_ms);
        self.touch_visual();
    }

    /// Settle only the row identified by the provider's call ID. An orphan,
    /// duplicate, or late result cannot manufacture a successful row.
    pub fn finish_tool_call(&mut self, call_id: &str, output: &str, error: Option<&str>) {
        let Some(index) = self.entries.iter().position(|entry| {
            entry.tool_call_id.as_deref() == Some(call_id) && entry.role == EntryRole::Tool
        }) else {
            return;
        };
        let failed = error.is_some();
        let at_ms = {
            let entry = &mut self.entries[index];
            let named = entry.text.clone();
            let at_ms = entry.at_ms;
            if let Some(error) = error {
                entry.role = EntryRole::ToolFailed;
                entry.text = format!("{named} · {}", tool_result_summary(error, true));
                entry.tool_detail = Some(bounded_tool_detail(error));
            } else {
                entry.role = EntryRole::ToolDone;
                entry.text = format!("{named} · {}", tool_result_summary(output, false));
                entry.tool_detail = Some(bounded_tool_detail(output));
            }
            entry.live = false;
            at_ms
        };
        // Complete the card the input delta began. Edit/Write/Read carry
        // their payload whole from the arguments; a shell card learns its
        // tail, outcome and pace only now, from the result that landed.
        if let Some(entry) = self.entries.get_mut(index) {
            match &mut entry.card {
                Some(ToolCard::Shell { tail, ok, secs, .. }) => {
                    *tail = shell_tail(if failed {
                        error.unwrap_or_default()
                    } else {
                        output
                    });
                    *ok = !failed;
                    *secs = Some((crate::session::now_ms() - at_ms).max(0) as f64 / 1000.0);
                }
                Some(ToolCard::Write { replaced, .. }) if !failed => {
                    *replaced = output.trim_start().starts_with("edited ");
                }
                _ => {}
            }
        }
        let opens_work_group = matches!(
            self.entries
                .get(index)
                .and_then(|entry| entry.card.as_ref()),
            Some(ToolCard::Edit { .. } | ToolCard::Write { .. })
        );
        if let Some(card) = self.entries[index].card.clone()
            && card.default_expanded(failed)
        {
            self.expanded_tools.insert(index);
        }
        if opens_work_group {
            self.open_work_group_for_edit(index);
        }
        self.touch_visual();
    }

    /// Mark calls with no observed terminal event as interrupted. Used for
    /// cancellation and turn/receiver termination; a late result is ignored.
    pub fn interrupt_tool_calls(&mut self) {
        for entry in &mut self.entries {
            if entry.role == EntryRole::Tool && entry.tool_call_id.is_some() {
                entry.role = EntryRole::ToolInterrupted;
                entry.text.push_str(" · interrupted (result not observed)");
                entry.live = false;
                entry.card = None;
            }
        }
        self.touch_visual();
    }

    /// Empty the transcript, which brings the startup screen back (this is
    /// what `/clear` does).
    pub fn clear(&mut self) {
        self.entries.clear();
        // The line an edit pointed at is gone from the screen.
        self.pending_edit = None;
        self.pending_fork = None;
        self.scroll = 0;
        self.follow = true;
        self.home_visible = false;
        self.home_reset_cursor();
        self.reset_selection();
        self.clear_follow_ups();
        self.touch_visual();
    }

    /// Whether the brief owns the transcript area: on an empty session, or
    /// after `/home`.
    pub fn home_showing(&self) -> bool {
        self.home.is_some() && (self.entries.is_empty() || self.home_visible)
    }

    /// Show the brief over an existing transcript (`/home`).
    pub fn open_home(&mut self) {
        if self.home.is_some() {
            self.home_visible = true;
            self.home_reset_cursor();
        }
    }

    /// Put the transcript back (`esc` on the brief). Leaves an empty session
    /// showing the brief, because there is nothing behind it to go back to.
    pub fn close_home(&mut self) {
        if !self.entries.is_empty() {
            self.home_visible = false;
        }
    }

    /// Cursor positions the brief may occupy, in reading order: the team rows
    /// that open something, then the `suggested` steps that can run.
    fn home_positions(&self) -> Vec<usize> {
        let Some(home) = &self.home else {
            return Vec::new();
        };
        let base = home.team_actions();
        let mut positions: Vec<usize> = (0..base).collect();
        positions.extend(
            (0..home.steps.len())
                .filter(|index| home.steps[*index].runnable)
                .map(|index| base + index),
        );
        positions
    }

    /// Point the brief at the next workspace step, not at a team row: the
    /// highlighted row is the one Enter opens, and indexing a fresh workspace
    /// outranks reading the board. A brief with only team rows selects one.
    pub fn home_reset_cursor(&mut self) {
        let Some(home) = &self.home else {
            self.home_cursor = 0;
            return;
        };
        let base = home.team_actions();
        let first_step = (0..home.steps.len()).find(|index| home.steps[*index].runnable);
        self.home_cursor = first_step.map(|index| base + index).unwrap_or(0); // 0 is a team row or nothing
    }

    /// Move the selection by `delta` rows, wrapping at both ends.
    ///
    /// Wrapping rather than clamping is deliberate: the list is three rows and
    /// the top row is the recommended one, so the fast way back to it is one
    /// key, not three.
    pub fn home_move(&mut self, delta: i32) {
        let positions = self.home_positions();
        if positions.is_empty() {
            return;
        }
        let Some(position) = positions
            .iter()
            .position(|index| *index == self.home_cursor)
        else {
            self.home_cursor = positions[0];
            return;
        };
        let len = positions.len() as i64;
        let next = (position as i64 + delta as i64).rem_euclid(len) as usize;
        self.home_cursor = positions[next];
    }

    /// Jump to step `index` (1-based, as it is printed) if it is runnable.
    pub fn home_jump(&mut self, index: usize) {
        if let Some(home) = &self.home {
            let step = index.saturating_sub(1);
            if home.steps.get(step).is_some_and(|step| step.runnable) {
                // Numbers keep addressing `suggested`: a team row has no chip,
                // so pressing one must never land on a row the screen did not
                // number.
                self.home_cursor = home.team_actions() + step;
            }
        }
    }

    /// The command under the selection, ready to be put in the prompt.
    pub fn home_command(&self) -> Option<String> {
        let home = self.home.as_ref()?;
        let base = home.team_actions();
        if self.home_cursor < base {
            return home.team_at(self.home_cursor)?.command.clone();
        }
        let step = home.steps.get(self.home_cursor - base)?;
        step.runnable.then(|| step.command.clone())
    }

    /// The prompt line `tab` writes: the command and a trailing space, so an
    /// argument can be typed without reaching for the arrow keys.
    pub fn home_draft(&self) -> Option<String> {
        Some(format!("{} ", self.home_command()?))
    }

    /// Focus one rail: 0 transcript, 1 context, 2 tasks, 3 diff.
    ///
    /// `pane_layout` is 0 while no rail is focused and 1 once one is, so a key
    /// that only navigates does not silently change the frame on a narrow
    /// terminal.
    pub fn focus_pane(&mut self, pane: u8) {
        self.active_pane = pane.min(3);
        self.pane_layout = if self.active_pane == 0 { 0 } else { 1 };
    }

    /// Tab / Shift+Tab: move through transcript, context, tasks, diff and wrap.
    pub fn cycle_pane(&mut self, forward: bool) {
        let next = if forward {
            (self.active_pane + 1) % 4
        } else {
            (self.active_pane + 3) % 4
        };
        self.focus_pane(next);
    }

    /// Ctrl+T: the task rail on demand, and the transcript back on the second
    /// press. Nothing is hidden permanently, because the transcript is home.
    pub fn toggle_tasks(&mut self) {
        if self.active_pane == 2 {
            self.focus_pane(0);
        } else {
            self.focus_pane(2);
        }
    }

    /// Reap finished jobs and mirror them into the task rail.
    ///
    /// Called once per frame tick. Mirroring rather than drawing the job list
    /// twice keeps the rail, `/tasks status` and the detail view reading from
    /// one set of facts.
    pub fn sync_jobs(&mut self) {
        self.jobs.poll();
        for job in self.jobs.newest_first() {
            let status = match job.status {
                JobStatus::Running => crate::tui::panes::tasks::TaskStatus::Running,
                JobStatus::Completed => crate::tui::panes::tasks::TaskStatus::Completed,
                JobStatus::Failed => crate::tui::panes::tasks::TaskStatus::Failed,
                JobStatus::Cancelled => crate::tui::panes::tasks::TaskStatus::Cancelled,
            };
            let detail = {
                let tail = job.tail(3).join("\n");
                if tail.is_empty() {
                    job.command.clone()
                } else {
                    tail
                }
            };
            if let Some(existing) = self.tasks_pane.tasks.iter_mut().find(|t| t.id == job.id) {
                existing.status = status;
                existing.result = Some(detail);
                existing.completed_at = if status == crate::tui::panes::tasks::TaskStatus::Running {
                    None
                } else {
                    existing.completed_at.clone()
                };
                existing.error = (status == crate::tui::panes::tasks::TaskStatus::Failed)
                    .then(|| format!("exit {}", job.exit.unwrap_or(-1)));
            } else {
                self.tasks_pane
                    .add_task(crate::tui::panes::tasks::BackgroundTask {
                        id: job.id.clone(),
                        name: format!("{} {}", job.id, job.status.label()),
                        description: job.command.clone(),
                        status,
                        progress: 0.0,
                        started_at: job.started_at.clone(),
                        completed_at: (status != crate::tui::panes::tasks::TaskStatus::Running)
                            .then(|| job.started_at.clone()),
                        error: (status == crate::tui::panes::tasks::TaskStatus::Failed)
                            .then(|| format!("exit {}", job.exit.unwrap_or(-1))),
                        result: Some(detail),
                    });
            }
        }
    }

    /// Try to receive a provider test result without blocking
    pub fn try_recv_provider_test_result(&mut self) -> Option<ProviderTestResult> {
        self.provider_test_rx.try_recv().ok()
    }

    /// Whether this screen knows a signed-in account. `account` is seeded
    /// from the credential store at launch and set again at the login success
    /// site, so it is the TUI's own answer and needs no keyring read here.
    pub fn signed_in(&self) -> bool {
        self.account.is_some()
    }

    /// Try to receive a minted MCP token without blocking.
    pub fn try_recv_mcp_token(&mut self) -> Option<McpTokenMinted> {
        self.mcp_token_rx.try_recv().ok()
    }

    /// Mint a hosted MCP token on a worker thread, the provider-test shape:
    /// the caller records that a mint is wanted and the answer arrives on
    /// `mcp_token_rx` for the run loop to apply. Returns whether a thread was
    /// started. No thread starts without a context, so a unit test that never
    /// filled `ctx` in (it must not open the keyring) also never networks.
    pub fn start_mcp_token_mint(&mut self) -> bool {
        if self.mcp_token_inflight {
            return false;
        }
        let Some(ctx) = self.ctx.clone() else {
            return false;
        };
        self.mcp_token_inflight = true;
        let tx = self.mcp_token_tx.clone();
        std::thread::spawn(move || {
            let result = match crate::cloud::signed_in_client(&ctx) {
                Ok(client) => client.mcp_token(),
                Err(error) => Err(memnoth_cloud_client::CloudError::ConfigError(format!(
                    "{error:#}"
                ))),
            };
            let _ = tx.send(McpTokenMinted { result });
        });
        true
    }

    /// Try to receive a provider's model list without blocking.
    pub fn try_recv_models_loaded(&mut self) -> Option<ModelsLoaded> {
        self.models_rx.try_recv().ok()
    }

    /// The last list for a provider, fresh or stale.
    pub fn cached_models(&self, provider: &str) -> Option<&CachedModels> {
        self.model_cache.get(provider)
    }

    /// Whether a provider's list is recent enough to open without a request.
    pub fn models_are_fresh(&self, provider: &str) -> bool {
        self.model_cache
            .get(provider)
            .is_some_and(|cached| cached.fetched_at.elapsed() < MODEL_LIST_TTL)
    }

    /// Forget one provider's list. Called when its key changes, because the
    /// list a keyless request could see is not the list that key can see.
    ///
    /// Any request already in flight is superseded, not merely forgotten: its
    /// answer may have been produced with the old key, so it must not land.
    pub fn invalidate_models(&mut self, provider: &str) {
        self.model_cache.remove(provider);
        self.models_inflight.remove(provider);
        self.model_request_seq = self.model_request_seq.saturating_add(1);
        self.model_latest
            .insert(provider.to_string(), self.model_request_seq);
    }

    /// Store a finished request and clear its in-flight mark. An answer older
    /// than the newest request for that provider is discarded.
    pub fn record_models(&mut self, result: &ModelsLoaded) {
        let latest = self
            .model_latest
            .get(&result.provider)
            .copied()
            .unwrap_or(0);
        if result.request_id < latest {
            return;
        }
        self.models_inflight.remove(&result.provider);
        // A failed refresh keeps the last successful list: replacing it with an
        // empty vector would turn "the endpoint is down" into "this provider
        // has no models" on the very next draw.
        let previous = self
            .model_cache
            .get(&result.provider)
            .map(|cached| cached.models.clone())
            .unwrap_or_default();
        let models = if result.error.is_some() && result.models.is_empty() {
            previous
        } else {
            result.models.clone()
        };
        self.model_cache.insert(
            result.provider.clone(),
            CachedModels {
                models,
                error: result.error.clone(),
                fetched_at: std::time::Instant::now(),
            },
        );
    }

    /// Ask one provider for its list, unless a request is already in flight or
    /// the cached answer is still fresh. Returns whether a thread was started.
    pub fn request_models(
        &mut self,
        provider: String,
        kind: crate::provider::Kind,
        base_url: String,
        key: Option<String>,
    ) -> bool {
        if self.models_inflight.contains(&provider) || self.models_are_fresh(&provider) {
            return false;
        }
        self.models_inflight.insert(provider.clone());
        self.model_request_seq = self.model_request_seq.saturating_add(1);
        let request_id = self.model_request_seq;
        self.model_latest.insert(provider.clone(), request_id);
        let tx = self.models_tx.clone();
        std::thread::spawn(move || {
            let result = crate::provider::fetch_provider_models(
                kind,
                &base_url,
                key.as_deref(),
                None,
                false,
                Some(&provider),
            );
            let (models, error) = match result {
                Ok(models) => (crate::provider::deduplicate_provider_models(models), None),
                Err(error) => (Vec::new(), Some(format!("{error:#}"))),
            };
            let _ = tx.send(ModelsLoaded {
                request_id,
                provider,
                models,
                error,
            });
        });
        true
    }

    /// Ask for a preset's list by name. Used by the rail and by the key form,
    /// where the provider being connected is not necessarily the configured one.
    /// `force` discards a fresh cache first (an explicit refresh, or a new key).
    pub fn request_provider_models(&mut self, provider: &str, force: bool) -> bool {
        let Some(info) = crate::connect::known_providers()
            .into_iter()
            .find(|info| info.name == provider)
        else {
            return false;
        };
        let configured = self
            .config
            .provider
            .as_ref()
            .filter(|section| section.name.as_deref() == Some(provider));
        let base_url = configured
            .and_then(|section| section.base_url.clone())
            .filter(|url| !url.trim().is_empty())
            .or_else(|| {
                (!info.default_base_url.is_empty()).then(|| info.default_base_url.to_string())
            });
        let Some(base_url) = base_url else {
            return false;
        };
        let key = configured
            .and_then(|_| crate::provider::Settings::load(&self.config).ok())
            .and_then(|settings| settings.api_key)
            .or_else(|| {
                crate::connect::get_provider_key(provider)
                    .ok()
                    .flatten()
                    .filter(|key| !key.trim().is_empty())
            })
            .or_else(|| crate::connect::provider_env_key(provider).map(|(key, _)| key));
        if force {
            self.invalidate_models(provider);
        }
        self.request_models(provider.to_string(), info.kind, base_url, key)
    }

    /// Try to receive a finished verb without blocking.
    pub fn try_recv_verb(&mut self) -> Option<VerbDone> {
        self.verb_rx.try_recv().ok()
    }

    /// Take the submitted line: trims it, resets the editor and history
    /// navigation, and leaves the transcript untouched.
    ///
    /// Enter while the `@` picker is open accepts the highlight instead of
    /// sending the half-written mention. The composer sets `pending_submit`
    /// directly, so this is the single point where that key can be redirected
    /// without a second key map.
    pub fn take_input(&mut self) -> String {
        if self.mentions.is_open() {
            self.accept_mention();
            return String::new();
        }
        let line = self.input.trim().to_string();
        self.input.clear();
        self.cursor = 0;
        self.composer_anchor = None;
        self.input_undo.clear();
        self.input_redo.clear();
        self.history_pos = None;
        self.draft.clear();
        line
    }

    /// Put a line in the composer as an editable draft. Never sends it.
    ///
    /// The Vault surface acts by handing over the command its action would run;
    /// this is where that line lands. The offers under the last answer no
    /// longer describe a draft being written, so they leave the screen.
    pub fn draft(&mut self, line: impl Into<String>) {
        self.input = line.into();
        self.cursor = self.input.chars().count();
        self.composer_anchor = None;
        self.sync_slash();
        self.clear_follow_ups();
    }

    /// Record a submitted line. Consecutive duplicates are collapsed: pressing
    /// enter twice should not mean "history up" twice.
    pub fn remember_history(&mut self, line: &str) {
        if line.is_empty() {
            return;
        }
        if self.history.last().map(String::as_str) != Some(line) {
            self.history.push(line.to_string());
        }
        self.history_pos = None;
    }

    /// Up: walk the open `@` picker, else the previous submitted line.
    ///
    /// The composer's key handler calls `cancel_completion()` before history;
    /// that method deliberately leaves the picker alone, so this is the point
    /// where Up becomes a mention-row key instead of a history key.
    pub fn history_prev(&mut self) {
        if self.mentions.is_open() {
            self.mentions.select_relative(-1);
            return;
        }
        if self.history.is_empty() {
            return;
        }
        match self.history_pos {
            None => {
                self.draft = self.input.clone();
                self.history_pos = Some(self.history.len() - 1);
            }
            Some(0) => {}
            Some(index) => self.history_pos = Some(index - 1),
        }
        if let Some(index) = self.history_pos {
            self.input = self.history[index].clone();
            self.cursor = self.input.chars().count();
        }
    }

    /// Down: walk the open `@` picker, else toward the drafted line.
    pub fn history_next(&mut self) {
        if self.mentions.is_open() {
            self.mentions.select_relative(1);
            return;
        }
        let Some(index) = self.history_pos else {
            return;
        };
        if index + 1 < self.history.len() {
            self.history_pos = Some(index + 1);
            self.input = self.history[index + 1].clone();
        } else {
            self.history_pos = None;
            self.input = self.draft.clone();
        }
        self.cursor = self.input.chars().count();
    }

    /// Save the current composer state before an edit, dropping redo.
    fn record_input_undo(&mut self) {
        if self
            .input_undo
            .last()
            .is_some_and(|(text, cursor)| text == &self.input && *cursor == self.cursor)
        {
            return;
        }
        self.input_undo.push((self.input.clone(), self.cursor));
        if self.input_undo.len() > 100 {
            self.input_undo.remove(0);
        }
        self.input_redo.clear();
    }

    /// Ctrl+Z: restore the previous composer snapshot.
    pub fn undo_input(&mut self) -> bool {
        let Some((input, cursor)) = self.input_undo.pop() else {
            return false;
        };
        self.input_redo
            .push((std::mem::replace(&mut self.input, input), self.cursor));
        self.cursor = cursor.min(self.input.chars().count());
        self.composer_anchor = None;
        true
    }

    /// Ctrl+Shift+Z / Ctrl+Y: reapply an undone composer edit.
    pub fn redo_input(&mut self) -> bool {
        let Some((input, cursor)) = self.input_redo.pop() else {
            return false;
        };
        self.input_undo
            .push((std::mem::replace(&mut self.input, input), self.cursor));
        self.cursor = cursor.min(self.input.chars().count());
        self.composer_anchor = None;
        true
    }

    /// The selected composer character range as sorted `(start, end)`.
    pub fn composer_selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.composer_anchor?;
        let len = self.input.chars().count();
        let cursor = self.cursor.min(len);
        let anchor = anchor.min(len);
        (anchor != cursor).then_some((anchor.min(cursor), anchor.max(cursor)))
    }

    /// The selected composer text, cloned for clipboard copy.
    pub fn selected_input(&self) -> Option<String> {
        let (start, end) = self.composer_selection_range()?;
        Some(self.input.chars().skip(start).take(end - start).collect())
    }

    /// Drop the composer selection range without changing the text.
    pub fn clear_composer_selection(&mut self) {
        self.composer_anchor = None;
    }

    /// Ctrl+Shift+A: select the whole draft.
    pub fn select_all_input(&mut self) {
        let len = self.input.chars().count();
        self.composer_anchor = Some(0);
        self.cursor = len;
    }

    fn begin_composer_selection(&mut self) {
        if self.composer_anchor.is_none() {
            self.composer_anchor = Some(self.cursor.min(self.input.chars().count()));
        }
    }

    fn delete_input_range(&mut self, start: usize, end: usize) {
        let start = start.min(self.input.chars().count());
        let end = end.min(self.input.chars().count());
        if start >= end {
            return;
        }
        let byte_start = char_index_to_byte(&self.input, start);
        let byte_end = char_index_to_byte(&self.input, end);
        self.input.replace_range(byte_start..byte_end, "");
        self.cursor = start;
    }

    /// Insert a whole paste at the cursor, replacing any selection.
    ///
    /// Line endings are normalised, and the single trailing newline a copied
    /// line carries is dropped. A paste is an edit, never a submit: the
    /// newline that says "copy ended here" must not become the Enter that
    /// sends the message. Newlines inside the pasted block stay.
    pub fn insert_paste(&mut self, text: &str) {
        let normalised = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = normalised.strip_suffix('\n').unwrap_or(&normalised);
        if text.is_empty() {
            return;
        }
        self.record_input_undo();
        if let Some((start, end)) = self.composer_selection_range() {
            self.delete_input_range(start, end);
            self.cursor = start;
        }
        self.composer_anchor = None;
        let byte = self.cursor_byte();
        self.input.insert_str(byte, text);
        self.cursor += text.chars().count();
        if !self.input.is_empty() && !self.follow_ups.is_empty() {
            self.clear_follow_ups();
        }
    }

    /// Insert one character at the cursor, replacing any selection.
    pub fn insert_char(&mut self, ch: char) {
        self.record_input_undo();
        if let Some((start, end)) = self.composer_selection_range() {
            self.delete_input_range(start, end);
            self.cursor = start;
        }
        self.composer_anchor = None;
        let byte = self.cursor_byte();
        self.input.insert(byte, ch);
        self.cursor += 1;
        // Typing is the person taking over: the offers from the last answer no
        // longer describe the line being written, so they leave the screen.
        if !self.input.is_empty() && !self.follow_ups.is_empty() {
            self.clear_follow_ups();
        }
    }

    /// Delete the selection, or the character before the cursor.
    pub fn backspace(&mut self) {
        if let Some((start, end)) = self.composer_selection_range() {
            self.record_input_undo();
            self.delete_input_range(start, end);
            self.composer_anchor = None;
            return;
        }
        if self.cursor == 0 {
            return;
        }
        self.record_input_undo();
        let end = self.cursor_byte();
        let start = self
            .input
            .char_indices()
            .nth(self.cursor - 1)
            .map(|(index, _)| index)
            .unwrap_or(0);
        self.input.replace_range(start..end, "");
        self.cursor -= 1;
        self.composer_anchor = None;
    }

    /// Delete the selection, or the character at the cursor.
    pub fn delete(&mut self) {
        if let Some((start, end)) = self.composer_selection_range() {
            self.record_input_undo();
            self.delete_input_range(start, end);
            self.composer_anchor = None;
            return;
        }
        if self.cursor >= self.input.chars().count() {
            return;
        }
        self.record_input_undo();
        let start = self.cursor_byte();
        let end = self
            .input
            .char_indices()
            .nth(self.cursor + 1)
            .map(|(index, _)| index)
            .unwrap_or(self.input.len());
        self.input.replace_range(start..end, "");
        self.composer_anchor = None;
    }

    /// Ctrl+Backspace / Ctrl+W / Alt+Backspace: delete the previous word.
    pub fn delete_word_back(&mut self) {
        if let Some((start, end)) = self.composer_selection_range() {
            self.record_input_undo();
            self.delete_input_range(start, end);
            self.composer_anchor = None;
            return;
        }
        let chars: Vec<char> = self.input.chars().collect();
        let end = self.cursor.min(chars.len());
        let mut start = end;
        while start > 0 && chars[start - 1].is_whitespace() {
            start -= 1;
        }
        while start > 0 && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        if start == end {
            return;
        }
        self.record_input_undo();
        self.delete_input_range(start, end);
        self.composer_anchor = None;
    }

    /// Ctrl+Delete / Alt+Delete: delete the next word.
    pub fn delete_word_forward(&mut self) {
        if let Some((start, end)) = self.composer_selection_range() {
            self.record_input_undo();
            self.delete_input_range(start, end);
            self.composer_anchor = None;
            return;
        }
        let chars: Vec<char> = self.input.chars().collect();
        let start = self.cursor.min(chars.len());
        let mut end = start;
        while end < chars.len() && chars[end].is_whitespace() {
            end += 1;
        }
        while end < chars.len() && !chars[end].is_whitespace() {
            end += 1;
        }
        if start == end {
            return;
        }
        self.record_input_undo();
        self.delete_input_range(start, end);
        self.composer_anchor = None;
    }

    /// Ctrl+U: delete from the start of the current input line to the cursor.
    pub fn delete_to_line_start(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        let end = self.cursor.min(chars.len());
        let start = chars[..end]
            .iter()
            .rposition(|&ch| ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        if start == end {
            return;
        }
        self.record_input_undo();
        self.delete_input_range(start, end);
        self.composer_anchor = None;
    }

    /// Ctrl+K: delete from the cursor to the end of the current input line.
    pub fn delete_to_line_end(&mut self) {
        let chars: Vec<char> = self.input.chars().collect();
        let start = self.cursor.min(chars.len());
        let end = chars[start..]
            .iter()
            .position(|&ch| ch == '\n')
            .map(|index| start + index)
            .unwrap_or(chars.len());
        if start == end {
            // At a line boundary delete the newline itself so Ctrl+K keeps
            // moving through a multi-line draft.
            if start < chars.len() && chars[start] == '\n' {
                self.record_input_undo();
                self.delete_input_range(start, start + 1);
                self.composer_anchor = None;
            }
            return;
        }
        self.record_input_undo();
        self.delete_input_range(start, end);
        self.composer_anchor = None;
    }

    /// Ctrl+X: cut the selected composer text to the clipboard.
    pub fn cut_input_selection(&mut self) -> Option<String> {
        let (start, end) = self.composer_selection_range()?;
        let text: String = self.input.chars().skip(start).take(end - start).collect();
        self.record_input_undo();
        self.delete_input_range(start, end);
        self.cursor = start;
        self.composer_anchor = None;
        Some(text)
    }

    /// One character left; collapses an active selection to its start.
    pub fn move_left(&mut self) {
        if let Some((start, _)) = self.composer_selection_range() {
            self.cursor = start;
            self.composer_anchor = None;
            return;
        }
        self.cursor = self.cursor.saturating_sub(1);
        self.composer_anchor = None;
    }

    /// Shift+Left: extend the selection one character left.
    pub fn move_left_extend(&mut self) {
        self.begin_composer_selection();
        self.cursor = self.cursor.saturating_sub(1);
    }

    /// One character right; collapses an active selection to its end.
    pub fn move_right(&mut self) {
        if let Some((_, end)) = self.composer_selection_range() {
            self.cursor = end;
            self.composer_anchor = None;
            return;
        }
        if self.cursor < self.input.chars().count() {
            self.cursor += 1;
        }
        self.composer_anchor = None;
    }

    /// Shift+Right: extend the selection one character right.
    pub fn move_right_extend(&mut self) {
        self.begin_composer_selection();
        if self.cursor < self.input.chars().count() {
            self.cursor += 1;
        }
    }

    /// Ctrl+Left / Alt+Left: move one word left, clearing the selection.
    pub fn move_word_left(&mut self) {
        self.composer_anchor = None;
        self.cursor = word_left_index(&self.input, self.cursor);
    }

    /// Ctrl+Shift+Left: extend the selection one word left.
    pub fn move_word_left_extend(&mut self) {
        self.begin_composer_selection();
        self.cursor = word_left_index(&self.input, self.cursor);
    }

    /// Ctrl+Right / Alt+Right: move one word right, clearing the selection.
    pub fn move_word_right(&mut self) {
        self.composer_anchor = None;
        self.cursor = word_right_index(&self.input, self.cursor);
    }

    /// Ctrl+Shift+Right: extend the selection one word right.
    pub fn move_word_right_extend(&mut self) {
        self.begin_composer_selection();
        self.cursor = word_right_index(&self.input, self.cursor);
    }

    /// Start of the input.
    pub fn move_home(&mut self) {
        self.cursor = 0;
        self.composer_anchor = None;
    }

    /// Shift+Home: select from the cursor to the start.
    pub fn move_home_extend(&mut self) {
        self.begin_composer_selection();
        self.cursor = 0;
    }

    /// End of the input.
    pub fn move_end(&mut self) {
        self.cursor = self.input.chars().count();
        self.composer_anchor = None;
    }

    /// Shift+End: select from the cursor to the end.
    pub fn move_end_extend(&mut self) {
        self.begin_composer_selection();
        self.cursor = self.input.chars().count();
    }

    /// Home: start of the current composer line.
    pub fn move_line_home(&mut self) {
        self.composer_anchor = None;
        let chars: Vec<char> = self.input.chars().collect();
        let cursor = self.cursor.min(chars.len());
        self.cursor = chars[..cursor]
            .iter()
            .rposition(|&ch| ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0);
    }

    /// Shift+Home: select to the start of the current line.
    pub fn move_line_home_extend(&mut self) {
        self.begin_composer_selection();
        let chars: Vec<char> = self.input.chars().collect();
        let cursor = self.cursor.min(chars.len());
        self.cursor = chars[..cursor]
            .iter()
            .rposition(|&ch| ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0);
    }

    /// End: end of the current composer line.
    pub fn move_line_end(&mut self) {
        self.composer_anchor = None;
        let chars: Vec<char> = self.input.chars().collect();
        let cursor = self.cursor.min(chars.len());
        self.cursor = chars[cursor..]
            .iter()
            .position(|&ch| ch == '\n')
            .map(|index| cursor + index)
            .unwrap_or(chars.len());
    }

    /// Shift+End: select to the end of the current line.
    pub fn move_line_end_extend(&mut self) {
        self.begin_composer_selection();
        let chars: Vec<char> = self.input.chars().collect();
        let cursor = self.cursor.min(chars.len());
        self.cursor = chars[cursor..]
            .iter()
            .position(|&ch| ch == '\n')
            .map(|index| cursor + index)
            .unwrap_or(chars.len());
    }

    /// Move the cursor to the same column on the previous input line.
    ///
    /// Columns are characters from the line start, so the caret stays where
    /// the eye expects it across a newline; a shorter target line puts it at
    /// its end. Returns false on the first line, where the caller hands Up to
    /// prompt history. Never edits the text and never submits it.
    pub fn move_line_up(&mut self) -> bool {
        let chars: Vec<char> = self.input.chars().collect();
        let cursor = self.cursor.min(chars.len());
        let line_start = chars[..cursor]
            .iter()
            .rposition(|&ch| ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        if line_start == 0 {
            return false;
        }
        let prev_end = line_start - 1;
        let prev_start = chars[..prev_end]
            .iter()
            .rposition(|&ch| ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        let column = cursor - line_start;
        let prev_len = prev_end - prev_start;
        self.cursor = prev_start + column.min(prev_len);
        true
    }

    /// Move the cursor to the same column on the next input line.
    ///
    /// Returns false on the last line, where the caller hands Down to prompt
    /// history (forward through it, or back to the draft being edited). Never
    /// edits the text and never submits it.
    pub fn move_line_down(&mut self) -> bool {
        let chars: Vec<char> = self.input.chars().collect();
        let cursor = self.cursor.min(chars.len());
        let line_start = chars[..cursor]
            .iter()
            .rposition(|&ch| ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0);
        let Some(newline) = chars[cursor..]
            .iter()
            .position(|&ch| ch == '\n')
            .map(|index| cursor + index)
        else {
            return false;
        };
        let next_start = newline + 1;
        let next_len = chars[next_start..]
            .iter()
            .position(|&ch| ch == '\n')
            .unwrap_or(chars.len() - next_start);
        let column = cursor - line_start;
        self.cursor = next_start + column.min(next_len);
        true
    }

    /// Shift+Up: extend the selection to the same column on the previous line
    /// (or to the start of the draft from the first line).
    pub fn move_line_up_extend(&mut self) {
        self.begin_composer_selection();
        if !self.move_line_up() {
            self.cursor = 0;
        }
    }

    /// Shift+Down: extend the selection to the same column on the next line
    /// (or to the end of the draft from the last line).
    pub fn move_line_down_extend(&mut self) {
        self.begin_composer_selection();
        if !self.move_line_down() {
            self.cursor = self.input.chars().count();
        }
    }

    /// Cache the composer's rendered text origin and wrapping for pointer
    /// selection/copy, refreshed on every draw.
    pub fn set_composer_geometry(
        &mut self,
        origin_x: u16,
        origin_y: u16,
        usable: usize,
        first_row: usize,
        visible_rows: usize,
    ) {
        self.composer_origin = (origin_x, origin_y);
        self.composer_usable = usable.max(1);
        self.composer_first_row = first_row;
        self.composer_visible_rows = visible_rows.max(1);
    }

    /// Map a screen cell over the composer to a character index in the draft.
    ///
    /// Every cell of the editor box belongs to the draft, not just the cells
    /// that hold letters: the prompt gutter maps to the start of its row, the
    /// empty tail after a short row maps to the end of that row, and the blank
    /// rows under the last line map to the end of the draft. A click anywhere
    /// in the input therefore places the cursor instead of falling through to
    /// the transcript behind it.
    pub fn composer_char_at_pointer(&self, x: u16, y: u16) -> Option<usize> {
        let (origin_x, origin_y) = self.composer_origin;
        let row = y.checked_sub(origin_y)? as usize;
        if row >= self.composer_visible_rows {
            return None;
        }
        let len = self.input.chars().count();
        let rows = composer_rows(&self.input, self.composer_usable);
        let absolute = self.composer_first_row + row;
        let Some((start, text)) = rows.get(absolute) else {
            // Below the last row: the nearest character is the draft's end.
            return Some(len);
        };
        let col = x.saturating_sub(origin_x) as usize;
        Some((start + col.min(text.chars().count())).min(len))
    }

    pub fn begin_composer_mouse_selection(&mut self, x: u16, y: u16) -> bool {
        let Some(pos) = self.composer_char_at_pointer(x, y) else {
            return false;
        };
        self.composer_anchor = Some(pos);
        self.cursor = pos;
        true
    }

    /// A press in the composer: place the cursor, or select the word under it
    /// when the same cell was pressed twice in a row quickly.
    ///
    /// Returns `false` when the press is outside the editor box, so the caller
    /// can hand it to the transcript behind it.
    pub fn click_composer_mouse(&mut self, x: u16, y: u16, now_ms: i64) -> bool {
        let Some(pos) = self.composer_char_at_pointer(x, y) else {
            return false;
        };
        let double = matches!(
            self.composer_last_click,
            Some((last_x, last_y, last_ms))
                if (last_x, last_y) == (x, y) && now_ms.saturating_sub(last_ms) <= DOUBLE_CLICK_MS
        );
        if double {
            let (start, end) = word_bounds(&self.input, pos);
            self.composer_anchor = Some(start);
            self.cursor = end;
            self.composer_word_selected = true;
            self.composer_last_click = None;
        } else {
            self.composer_last_click = Some((x, y, now_ms));
            self.composer_anchor = Some(pos);
            self.cursor = pos;
            self.composer_word_selected = false;
        }
        true
    }

    pub fn extend_composer_mouse_selection(&mut self, x: u16, y: u16) {
        if self.composer_anchor.is_none() {
            return;
        }
        if let Some(pos) = self.composer_char_at_pointer(x, y) {
            self.cursor = pos;
        } else if y < self.composer_origin.1 {
            self.cursor = 0;
        } else if y
            >= self
                .composer_origin
                .1
                .saturating_add(self.composer_visible_rows as u16)
        {
            self.cursor = self.input.chars().count();
        } else if x < self.composer_origin.0 {
            if let Some(pos) = self.composer_char_at_pointer(self.composer_origin.0, y) {
                self.cursor = pos;
            }
        } else if let Some(pos) = self.composer_char_at_pointer(
            self.composer_origin
                .0
                .saturating_add(self.composer_usable as u16),
            y,
        ) {
            self.cursor = pos;
        }
    }

    pub fn finish_composer_mouse_selection(&mut self) -> Option<String> {
        self.composer_anchor?;
        let text = self.selected_input();
        self.composer_anchor = None;
        self.composer_word_selected = false;
        text
    }

    /// Scroll up one page and stop following.
    pub fn page_up(&mut self) {
        self.follow = false;
        self.scroll = self.scroll.saturating_sub(self.view_height.max(1));
    }

    /// Scroll to the oldest line. Plain `Home` owns the transcript; `ctrl-a`
    /// still moves the composer cursor to the start of its line.
    pub fn to_top(&mut self) {
        self.scroll = 0;
        self.follow = false;
    }

    /// Move the transcript by one wheel notch.
    ///
    /// A touchpad sends a stream of these, so the step is small enough that one
    /// flick is not a page. Scrolling up stops following — a view that jumps
    /// back to the newest line the moment an answer lands cannot be read — and
    /// scrolling to the end resumes it, exactly as `page_down` does.
    pub fn wheel(&mut self, lines: usize, up: bool) {
        let step = lines.max(1);
        if up {
            self.follow = false;
            self.scroll = self.scroll.saturating_sub(step);
            return;
        }
        self.scroll = self.scroll.saturating_add(step);
        if self.scroll >= self.max_scroll() {
            self.to_bottom();
        }
    }

    /// Where a visual row lives in the content, independent of wrapping.
    /// Padding rows have no entry, so they cannot start a drag; an extension
    /// onto one resolves to the nearest text row above it.
    fn visual_key(rows: &[VisualLine], index: usize) -> Option<(usize, usize)> {
        let entry = rows.get(index)?.4?;
        let offset = rows[..index]
            .iter()
            .rev()
            .take_while(|row| row.4 == Some(entry))
            .count();
        Some((entry, offset))
    }

    fn visual_index_for_key(rows: &[VisualLine], key: (usize, usize)) -> Option<usize> {
        let mut found = None;
        let mut offset = 0;
        for (index, row) in rows.iter().enumerate() {
            if row.4 == Some(key.0) {
                if offset == key.1 {
                    return Some(index);
                }
                found = Some(index);
                offset += 1;
            }
        }
        // The entry may have lost rows (a tool run folded). Keep the selection
        // on its last surviving line rather than dropping the whole drag.
        found
    }

    /// Recompute the screen coordinates of a drag after the transcript or the
    /// wrapping changed. Called from the drawer, so the highlight follows the
    /// same passage even through a resize.
    pub(crate) fn sync_selection(&mut self, rows: &[VisualLine]) {
        self.selection_anchor = self
            .selection_anchor_key
            .and_then(|key| Self::visual_index_for_key(rows, key));
        let Some((first, last)) = self.selection_key else {
            // A click that never became a drag must not copy a single line.
            self.selection = None;
            return;
        };
        let (Some(first), Some(last)) = (
            Self::visual_index_for_key(rows, first),
            Self::visual_index_for_key(rows, last),
        ) else {
            self.reset_selection();
            return;
        };
        self.selection = Some((first.min(last), first.max(last)));
    }

    /// Resolve a terminal row to an absolute visual-line index in the current
    /// viewport. The transcript's first row is `transcript_origin_y`, not a
    /// hard-coded one: a narrow window drops the header.
    pub fn visual_line_at_pointer(&self, row: u16) -> Option<usize> {
        let offset = row.checked_sub(self.transcript_origin_y)? as usize;
        if offset >= self.view_height {
            return None;
        }
        let line = self.scroll.saturating_add(offset);
        (line < self.visual_rows_cached(self.view_width).len()).then_some(line)
    }

    /// Start a drag on a visual line. The anchor is recorded by content so it
    /// survives a re-wrap; the screen index is kept for immediate highlighting.
    pub fn begin_selection(&mut self, line: usize) {
        let Some(key) = Self::visual_key(&self.visual_rows_cached(self.view_width), line) else {
            self.reset_selection();
            return;
        };
        self.selection_anchor_key = Some(key);
        // The drag has not covered anything yet: only an anchor exists. A
        // click without movement still ends with no selection to copy.
        self.selection_key = None;
        self.selection_anchor = Some(line);
        self.selection = None;
    }

    /// Extend the active selection to another visual line.
    pub fn extend_selection(&mut self, line: usize) {
        let Some(anchor) = self.selection_anchor_key else {
            return;
        };
        let rows = self.visual_rows_cached(self.view_width);
        // A padding row carries no entry; fall back to the closest text row.
        let key = Self::visual_key(&rows, line).or_else(|| {
            (0..line)
                .rev()
                .find_map(|index| Self::visual_key(&rows, index))
        });
        let Some(key) = key else {
            return;
        };
        self.selection_key = Some((anchor.min(key), anchor.max(key)));
        self.sync_selection(&rows);
    }

    /// Drop the drag state. Called by `/clear`, a session switch and a `/cd`
    /// retarget, where the old rows no longer exist.
    pub fn reset_selection(&mut self) {
        self.selection_anchor = None;
        self.selection = None;
        self.selection_anchor_key = None;
        self.selection_key = None;
    }

    /// Finish the drag and return selected transcript text for clipboard copy.
    pub fn finish_selection(&mut self) -> Option<String> {
        self.selection_anchor_key = None;
        let keys = self.selection_key.take()?;
        let rows = self.visual_rows_cached(self.view_width);
        let first = Self::visual_index_for_key(&rows, keys.0)?;
        let last = Self::visual_index_for_key(&rows, keys.1)?;
        self.selection = None;
        self.selection_anchor = None;
        let text = rows[first.min(last)..=first.max(last)]
            .iter()
            .map(|(_, line, _, _, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string();
        (!text.is_empty()).then_some(text)
    }

    /// Cache the home screen's visible text so mouse selection copies exactly
    /// the rows the current layout rendered, including its compact variants.
    pub fn set_home_selection_rows(&mut self, x: u16, y: u16, width: u16, rows: Vec<String>) {
        self.home_selection_origin = (x, y);
        self.home_selection_width = width;
        self.home_selection_lines = rows;
        if let Some((first, last)) = self.home_selection {
            let end = self.home_selection_lines.len().saturating_sub(1);
            if self.home_selection_lines.is_empty() {
                self.home_selection = None;
                self.home_selection_anchor = None;
            } else {
                self.home_selection = Some((first.min(end), last.min(end)));
            }
        }
    }

    /// Map a pointer within the home content pane to its rendered row.
    pub fn home_selection_line_at(&self, x: u16, y: u16) -> Option<usize> {
        let (origin_x, origin_y) = self.home_selection_origin;
        let row = y.checked_sub(origin_y)? as usize;
        (x >= origin_x
            && x < origin_x.saturating_add(self.home_selection_width)
            && row < self.home_selection_lines.len())
        .then_some(row)
    }

    pub fn extend_home_selection(&mut self, row: usize) {
        if let Some(anchor) = self.home_selection_anchor {
            let end = self.home_selection_lines.len().saturating_sub(1);
            if !self.home_selection_lines.is_empty() {
                let row = row.min(end);
                self.home_selection = Some((anchor.min(row), anchor.max(row)));
            }
        }
    }

    pub fn finish_home_selection(&mut self) -> Option<String> {
        self.home_selection_anchor = None;
        let (first, last) = self.home_selection?;
        let text = self
            .home_selection_lines
            .iter()
            .skip(first)
            .take(last.saturating_sub(first) + 1)
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        (!text.is_empty()).then_some(text)
    }

    pub fn set_rail_selection_rows(&mut self, x: u16, y: u16, width: u16, rows: Vec<String>) {
        self.rail_selection_origin = (x, y);
        self.rail_selection_width = width;
        self.rail_selection_lines = rows;
        if let Some((first, last)) = self.rail_selection {
            let end = self.rail_selection_lines.len().saturating_sub(1);
            if self.rail_selection_lines.is_empty() {
                self.rail_selection = None;
                self.rail_selection_anchor = None;
            } else {
                self.rail_selection = Some((first.min(end), last.min(end)));
            }
        }
    }

    pub fn rail_selection_line_at(&self, x: u16, y: u16) -> Option<usize> {
        let (origin_x, origin_y) = self.rail_selection_origin;
        let row = y.checked_sub(origin_y)? as usize;
        (x >= origin_x
            && x < origin_x.saturating_add(self.rail_selection_width)
            && row < self.rail_selection_lines.len())
        .then_some(row)
    }

    pub fn extend_rail_selection(&mut self, row: usize) {
        if let Some(anchor) = self.rail_selection_anchor {
            let end = self.rail_selection_lines.len().saturating_sub(1);
            if !self.rail_selection_lines.is_empty() {
                let row = row.min(end);
                self.rail_selection = Some((anchor.min(row), anchor.max(row)));
            }
        }
    }

    pub fn finish_rail_selection(&mut self) -> Option<String> {
        self.rail_selection_anchor = None;
        let (first, last) = self.rail_selection?;
        let text = self
            .rail_selection_lines
            .iter()
            .skip(first)
            .take(last.saturating_sub(first) + 1)
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        (!text.is_empty()).then_some(text)
    }

    /// Scroll down one page; reaching the end resumes following.
    pub fn page_down(&mut self) {
        self.scroll = self.scroll.saturating_add(self.view_height.max(1));
        if self.scroll >= self.max_scroll() {
            self.to_bottom();
        }
    }

    /// Snap to the newest line.
    pub fn to_bottom(&mut self) {
        self.scroll = self.max_scroll();
        self.follow = true;
    }

    /// Apply the draw-time scroll rule: following pins to the exact last page,
    /// otherwise the offset is clamped to what still exists. Every path that
    /// can change the row count or the viewport goes through this, so a resize,
    /// a new turn, `/clear`, a session switch and `/cd` cannot leave an offset
    /// pointing past the end.
    pub fn clamp_scroll(&mut self) {
        let max = self.max_scroll();
        if self.follow {
            self.scroll = max;
        } else {
            self.scroll = self.scroll.min(max);
        }
    }

    /// The last scroll offset that still shows content. Uses the cached rows,
    /// so even the footer's percentage and a wheel notch are O(1) on an idle
    /// frame rather than a full re-wrap.
    pub fn max_scroll(&self) -> usize {
        self.visual_rows_cached(self.view_width)
            .len()
            .saturating_sub(self.view_height.max(1))
    }

    /// Remember the viewport measured during the last draw.
    pub fn set_viewport(&mut self, width: usize, height: usize) {
        self.view_width = width.max(1);
        self.view_height = height.max(1);
    }

    /// Remember where the transcript starts on screen, for pointer hit-testing.
    pub fn set_transcript_origin(&mut self, y: u16) {
        self.transcript_origin_y = y;
    }

    /// The wrapped transcript, one entry possibly spanning many lines.
    ///
    /// Wrapping here rather than in the widget is what makes scrolling exact:
    /// the offset is in visual lines, so `PgUp` moves by a screen and the last
    /// page is not an estimate.
    /// One rendered transcript line: its role, its text, and whether it opens
    /// its entry (the thinking header, for instance, is the only line a
    /// collapsed block has).
    pub fn visual_lines(
        &self,
        width: usize,
    ) -> Vec<(EntryRole, ratatui::text::Line<'static>, bool, Option<usize>)> {
        self.visual_rows_cached(width)
            .iter()
            .map(|(role, line, header, follow, _entry, _target)| {
                (*role, line.clone(), *header, *follow)
            })
            .collect()
    }

    /// Mark the rendered transcript as changed. Every writer of visual state
    /// calls this; the cache key also folds in a cheap fingerprint, so a direct
    /// field write cannot leave a stale frame on screen.
    pub(crate) fn touch_visual(&mut self) {
        self.visual_revision = self.visual_revision.wrapping_add(1);
    }

    /// Cheap cache key. The revision is the primary signal; the fingerprint is
    /// a safety net for state that is written directly (a config load, a test,
    /// an overlay) and deliberately bypasses `touch_visual`. It reads only
    /// lengths and flags — no allocation, no wrapping, no formatting.
    fn visual_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.visual_revision.hash(&mut hash);
        (self.thinking_view as u8).hash(&mut hash);
        (self.detail_mode as u8).hash(&mut hash);
        self.tool_cards.hash(&mut hash);
        // Set/map iteration order is not stable, so fold contents in as a
        // xor of per-item hashes: order-free, and a changed card state
        // still changes the key.
        let mut folded = 0u64;
        for index in &self.expanded_tools {
            folded ^= (*index as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
        folded.hash(&mut hash);
        let mut folded = 0u64;
        for (index, fold) in &self.fold_pos {
            folded ^=
                (*index as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9) ^ u64::from(fold.to_bits());
        }
        folded.hash(&mut hash);
        self.follow_ups.len().hash(&mut hash);
        self.follow_up_focus.hash(&mut hash);
        let mut has_live = false;
        for entry in &self.entries {
            (entry.role as u8).hash(&mut hash);
            entry.text.len().hash(&mut hash);
            has_live |= entry.live;
            entry.live.hash(&mut hash);
            entry.agent_failed.hash(&mut hash);
            entry.expanded.hash(&mut hash);
            entry.group_expanded.hash(&mut hash);
            entry.duration_ms.is_some().hash(&mut hash);
            entry.at_ms.hash(&mut hash);
            entry.stats.as_ref().map_or(0, String::len).hash(&mut hash);
            entry
                .tool_detail
                .as_ref()
                .map_or(0, String::len)
                .hash(&mut hash);
            entry
                .follow_ups
                .iter()
                .fold(0usize, |sum, item| {
                    sum.wrapping_add(item.label.len())
                        .wrapping_add(item.prompt.len())
                })
                .hash(&mut hash);
            // A card's content is part of what the row says; lengths are
            // enough here because a changed payload also arrives with a
            // role or detail change the hashes above already see.
            match &entry.card {
                Some(ToolCard::Edit {
                    path,
                    old,
                    new,
                    at_ms,
                }) => {
                    1u8.hash(&mut hash);
                    path.len().hash(&mut hash);
                    old.len().hash(&mut hash);
                    new.len().hash(&mut hash);
                    at_ms.hash(&mut hash);
                }
                Some(ToolCard::Write {
                    path,
                    new,
                    replaced,
                }) => {
                    2u8.hash(&mut hash);
                    path.len().hash(&mut hash);
                    new.len().hash(&mut hash);
                    replaced.hash(&mut hash);
                }
                Some(ToolCard::Read { items }) => {
                    3u8.hash(&mut hash);
                    items.len().hash(&mut hash);
                    for (path, range) in items {
                        path.len().hash(&mut hash);
                        range.hash(&mut hash);
                    }
                }
                Some(ToolCard::Shell {
                    cmd,
                    tail,
                    ok,
                    secs,
                }) => {
                    4u8.hash(&mut hash);
                    cmd.len().hash(&mut hash);
                    tail.len().hash(&mut hash);
                    ok.hash(&mut hash);
                    secs.map_or(0, |secs| secs.to_bits()).hash(&mut hash);
                }
                None => 0u8.hash(&mut hash),
            }
        }
        // A live reasoning header reads the clock. Refresh it on a coarse
        // bucket instead of freezing the timer or re-wrapping every frame.
        if has_live {
            let now = crate::session::now_ms();
            let fine = self.entries.iter().any(|entry| {
                entry.live && matches!(entry.role, EntryRole::Agent | EntryRole::Compaction)
            });
            (if fine { now / 100 } else { now / 1000 }).hash(&mut hash);
        }
        hash.finish()
    }

    /// The wrapped transcript, cached by `(fingerprint, width)`. An idle frame
    /// gets the same `Rc` back instead of re-wrapping every row.
    pub(crate) fn visual_rows_cached(&self, width: usize) -> std::rc::Rc<Vec<VisualLine>> {
        let width = width.max(1);
        let fingerprint = self.visual_fingerprint();
        if let Some((cached_key, cached_width, rows)) = self.visual_cache.borrow().as_ref()
            && *cached_key == fingerprint
            && *cached_width == width
        {
            return std::rc::Rc::clone(rows);
        }
        let rows = std::rc::Rc::new(self.build_visual_lines(width));
        *self.visual_cache.borrow_mut() = Some((fingerprint, width, std::rc::Rc::clone(&rows)));
        rows
    }

    /// The one-row reasoning summary for a turn: all phases share one header.
    /// Live streams show elapsed reasoning; settled turns show total duration
    /// and the opening clause of the latest block when its body is not shown.
    ///
    /// `body_shown` is what keeps the row honest: when the reasoning is already
    /// visible under it, a preview would print the same block twice and the
    /// header would be spending a line to say nothing.
    fn thinking_group_header(
        &self,
        entries: &[&Entry],
        width: usize,
        body_shown: bool,
        total_ms: i64,
        live: bool,
        phases: usize,
    ) -> String {
        let duration = thinking_duration(total_ms);
        if live {
            return if phases > 1 {
                format!("Thinking · {duration} · {phases} phases")
            } else {
                format!("Thinking · {duration}")
            };
        }
        let settled = entries.iter().any(|entry| entry.duration_ms.is_some());
        let mut head = if settled {
            format!("Thought for {duration}")
        } else {
            "Thinking".to_string()
        };
        if phases > 1 {
            head.push_str(&format!(" · {phases} phases"));
        }
        if body_shown {
            return head;
        }
        let Some(entry) = entries
            .iter()
            .rev()
            .find(|entry| !entry.text.trim().is_empty())
        else {
            return head;
        };
        let body_chars = entry.text.trim().chars().count();
        match reasoning_gist(&entry.text) {
            Some(gist) if body_chars >= gist.chars().count().saturating_mul(2) => {
                let budget = width.saturating_sub(head.chars().count() + 3);
                if budget < 16 {
                    head
                } else {
                    format!("{head} · {}", clip_plain(&gist, budget))
                }
            }
            _ => head,
        }
    }

    /// The transcript plus the entry each row came from, for hit-testing a
    /// historical header. The public four-tuple stays the stable view for
    /// tests and the drawing code that does not need the index.
    pub fn visual_lines_with_entries(&self, width: usize) -> Vec<VisualLine> {
        (*self.visual_rows_cached(width)).clone()
    }

    /// Build the wrapped transcript. Only called on a cache miss; everything
    /// that decides what a row says lives here and nowhere else.
    fn build_visual_lines(&self, width: usize) -> Vec<VisualLine> {
        // Every row is drawn after a [`GUTTER`]-wide glyph, so the text may only
        // use what is left of the pane. Wrapping to the full width let the
        // terminal re-wrap the last word onto a line of its own.
        let width = width.saturating_sub(GUTTER).max(1);
        let mut out = Vec::new();
        let mut seen_thinking: std::collections::HashSet<(usize, usize)> =
            std::collections::HashSet::new();
        let mut seen_work: std::collections::HashSet<(usize, usize)> =
            std::collections::HashSet::new();
        let mut seen_focus: std::collections::HashSet<(usize, usize)> =
            std::collections::HashSet::new();
        for (index, entry) in self.entries.iter().enumerate() {
            let turn = self.turn_range(index);
            if self.detail_mode == DetailMode::Focus
                && (entry.role == EntryRole::Thinking || Self::is_work_role(entry.role))
            {
                if seen_focus.insert(turn) {
                    self.push_focus_group(&mut out, width, index);
                }
                continue;
            }
            if entry.role == EntryRole::Compaction {
                if out.last().is_some_and(|row| row.1.width() > 0) {
                    push_air(&mut out);
                }
                let t = crate::tui::theme::tokens();
                let now = crate::session::now_ms();
                let head = if entry.live {
                    format!(
                        "Compacting · {}",
                        format_agent_duration(now.saturating_sub(entry.at_ms).max(0))
                    )
                } else if let Some(stats) = entry.stats.as_deref().filter(|stats| !stats.is_empty())
                {
                    format!("Compaction · {stats}")
                } else {
                    "Compaction".to_string()
                };
                out.push((
                    EntryRole::Compaction,
                    ratatui::text::Line::from(head),
                    true,
                    None,
                    Some(index),
                    Some(DetailTarget::Entry(index)),
                ));
                if entry.live {
                    if let Some(detail) = entry
                        .tool_detail
                        .as_deref()
                        .map(str::trim)
                        .filter(|detail| !detail.is_empty())
                    {
                        let line = ratatui::text::Line::from(ratatui::text::Span::styled(
                            detail.to_string(),
                            ratatui::style::Style::default()
                                .fg(t.muted)
                                .add_modifier(ratatui::style::Modifier::ITALIC),
                        ));
                        out.push((EntryRole::Compaction, line, false, None, Some(index), None));
                    }
                } else if !entry.text.trim().is_empty() {
                    let rendered = crate::tui::markdown::lines(entry.text.trim(), width);
                    let total = rendered.len();
                    let collapsed = !entry.expanded && total > COMPACTION_PREVIEW_LINES;
                    let keep = if collapsed {
                        COMPACTION_PREVIEW_LINES
                    } else {
                        total
                    };
                    for line in rendered.into_iter().take(keep) {
                        out.push((EntryRole::Compaction, line, false, None, Some(index), None));
                    }
                    if collapsed {
                        let remaining = total - keep;
                        let line = ratatui::text::Line::from(ratatui::text::Span::styled(
                            format!("… {remaining} more lines · click or o to expand"),
                            ratatui::style::Style::default().fg(t.muted),
                        ));
                        out.push((
                            EntryRole::Compaction,
                            line,
                            false,
                            None,
                            Some(index),
                            Some(DetailTarget::Entry(index)),
                        ));
                    }
                }
                let next_is_user = self
                    .entries
                    .get(index + 1)
                    .is_some_and(|next| next.role == EntryRole::User);
                if index + 1 < self.entries.len() && !next_is_user {
                    push_air(&mut out);
                }
                continue;
            }
            if entry.role == EntryRole::Agent {
                if out.last().is_some_and(|row| row.1.width() > 0) {
                    push_air(&mut out);
                }
                let t = crate::tui::theme::tokens();
                let role_name = agent_display_name(entry.tool_name.as_deref().unwrap_or("agent"));
                let now = crate::session::now_ms();
                let head = if entry.live {
                    format!(
                        "{role_name} working · {}",
                        format_agent_duration(now.saturating_sub(entry.at_ms).max(0))
                    )
                } else {
                    let state = if entry.agent_failed {
                        "failed"
                    } else {
                        "finished"
                    };
                    match entry.stats.as_deref().filter(|stats| !stats.is_empty()) {
                        Some(stats) => format!("{role_name} {state} · {stats}"),
                        None => format!("{role_name} {state}"),
                    }
                };
                out.push((
                    EntryRole::Agent,
                    ratatui::text::Line::from(head),
                    true,
                    None,
                    Some(index),
                    Some(DetailTarget::Entry(index)),
                ));
                let task = entry.text.trim();
                if !task.is_empty() {
                    for chunk in wrap_text(task, width) {
                        let line = ratatui::text::Line::from(ratatui::text::Span::styled(
                            chunk,
                            ratatui::style::Style::default().fg(t.muted),
                        ));
                        out.push((EntryRole::Agent, line, false, None, Some(index), None));
                    }
                }
                if entry.live {
                    if let Some(activity) = entry
                        .tool_detail
                        .as_deref()
                        .map(str::trim)
                        .filter(|activity| !activity.is_empty() && *activity != "delegated")
                    {
                        let line = ratatui::text::Line::from(ratatui::text::Span::styled(
                            format!("· {}", clip_plain(activity, width.saturating_sub(3).max(8))),
                            ratatui::style::Style::default()
                                .fg(t.muted)
                                .add_modifier(ratatui::style::Modifier::ITALIC),
                        ));
                        out.push((EntryRole::Agent, line, false, None, Some(index), None));
                    }
                } else if entry.expanded
                    && let Some(detail) = entry
                        .tool_detail
                        .as_deref()
                        .map(str::trim)
                        .filter(|detail| !detail.is_empty())
                {
                    for chunk in wrap_text(detail, width.saturating_sub(2)) {
                        let line = ratatui::text::Line::from(ratatui::text::Span::styled(
                            format!("  {chunk}"),
                            ratatui::style::Style::default().fg(t.muted),
                        ));
                        out.push((EntryRole::Agent, line, false, None, Some(index), None));
                    }
                }
                let next_is_user = self
                    .entries
                    .get(index + 1)
                    .is_some_and(|next| next.role == EntryRole::User);
                if index + 1 < self.entries.len() && !next_is_user {
                    push_air(&mut out);
                }
                continue;
            }
            if entry.role == EntryRole::Thinking {
                if seen_thinking.insert(turn) {
                    let indices = self.turn_group_indices(index, TurnGroupKind::Thinking);
                    self.push_thinking_group(&mut out, width, &indices);
                }
                continue;
            }
            if Self::is_work_role(entry.role) {
                if seen_work.insert(turn) {
                    let indices = self.turn_group_indices(index, TurnGroupKind::Work);
                    self.push_work_group(&mut out, width, &indices);
                }
                continue;
            }
            // A user turn opens with a blank visual line. It is the top padding
            // of the ash card, not a rule and not a glyph: a `❯` on an empty
            // row would read as a second prompt. The trailing padding is added
            // after the message's rows, so both pads are real visual lines and
            // the viewport, follow and hit-test math stay exact.
            if entry.role == EntryRole::User {
                // One unbanded row of air at the end of the previous turn,
                // mirroring the gap below this card: without it the last
                // answer/info line sits directly on the card's grey top pad.
                // A previous user turn already ends with that gap after its
                // card, so consecutive prompts do not double it. The banded
                // top pad itself is unconditional, so even the first card of
                // a transcript is padded instead of sitting flush at the top.
                if index > 0 && self.entries[index - 1].role != EntryRole::User {
                    push_air(&mut out);
                }
                out.push((
                    EntryRole::User,
                    ratatui::text::Line::from(""),
                    false,
                    None,
                    None,
                    None,
                ));
            }
            if entry.role == EntryRole::Error {
                // A compact notice, not a stack trace: the host it failed on,
                // then the next action. No URL path reaches the screen.
                let lines = error_display_lines(&entry.text, width);
                for (position, line) in lines.into_iter().enumerate() {
                    out.push((
                        EntryRole::Error,
                        line,
                        position == 0,
                        None,
                        Some(index),
                        None,
                    ));
                }
                continue;
            }
            // One unbanded row of air between the activity stack and the
            // answer it produced. Thinking and Work are metadata; the reply is
            // the artifact and starts after a breath, never on its glyph.
            if entry.role == EntryRole::Answer
                && out.last().is_some_and(|row| row.1.width() > 0)
                && out.last().is_some_and(|row| {
                    matches!(
                        row.0,
                        EntryRole::Thinking
                            | EntryRole::Tool
                            | EntryRole::ToolDone
                            | EntryRole::ToolFailed
                            | EntryRole::ToolInterrupted
                            | EntryRole::Agent
                            | EntryRole::Error
                    )
                })
            {
                push_air(&mut out);
            }
            let text = entry.text.clone();
            // An answer is markdown and is rendered as such: headings without
            // their hashes, bullets with a hanging indent, code without its
            // backticks. A prompt or an info row is text the person typed or
            // the session printed, so it is wrapped and never reinterpreted.
            let rendered: Vec<ratatui::text::Line<'static>> = match entry.role {
                EntryRole::Answer | EntryRole::Info => crate::tui::markdown::lines(&text, width),
                _ => wrap_text(&text, width)
                    .into_iter()
                    .map(ratatui::text::Line::from)
                    .collect(),
            };
            let is_answer = entry.role == EntryRole::Answer;
            let stats = if !entry.live {
                entry.stats.clone()
            } else {
                None
            };
            for (position, line) in rendered.into_iter().enumerate() {
                // No trailing caret on the last line: while streaming it reads
                // as a stray block at the end of the person's text, and if a
                // live flag ever outlives its turn it stays there forever.
                // Motion lives in the gutter glyphs instead.
                out.push((entry.role, line, position == 0, None, Some(index), None));
            }
            // Close the user's card with the same blank padded row that opened
            // it. It carries no glyph and no author word — only space inside
            // the band — and it is counted like any other visual line.
            if entry.role == EntryRole::User {
                out.push((
                    EntryRole::User,
                    ratatui::text::Line::from(""),
                    false,
                    None,
                    None,
                    None,
                ));
            }
            // One unbanded row of air after the user's card. Without it the
            // next reasoning header sits directly on the surface band and the
            // turn reads as one dense block. When the next entry is another
            // user turn (a steer), suppress it: the two cards' banded pads
            // already separate them, and an unbanded row between would slit
            // the band in two.
            let next_is_user = self
                .entries
                .get(index + 1)
                .is_some_and(|next| next.role == EntryRole::User);
            if entry.role == EntryRole::User && !next_is_user {
                push_air(&mut out);
            }
            // The pace line belongs to the answer, not to the session. Give it
            // its own row of air so the answer is not followed immediately by
            // a second line of numbers. The next user's leading blank closes
            // the gap before their card.
            if is_answer && let Some(stats) = stats {
                push_air(&mut out);
                out.push((
                    EntryRole::Info,
                    ratatui::text::Line::from(stats),
                    false,
                    None,
                    None,
                    Some(DetailTarget::Evidence(index)),
                ));
            }
            // Concrete follow-ups live in the transcript flow, directly under
            // the answer they belong to. They are data, not widgets: one row
            // per button, so scrolling and mouse hit-testing stay exact.
            if is_answer
                && let Some((_owner, items)) =
                    self.follow_ups.iter().find(|(owner, _)| *owner == index)
            {
                if !items.is_empty() {
                    // One row of air before the buttons so they read as a
                    // separate offer, not as more answer text.
                    push_air(&mut out);
                }
                for (position, item) in items.iter().enumerate() {
                    let focused = self.follow_up_focus == Some(position);
                    let marker = if focused { "▸" } else { " " };
                    let prefix = format!("{marker} [{}] ", position + 1);
                    let avail = width.saturating_sub(prefix.chars().count()).max(1);
                    // Long labels wrap under the label text instead of
                    // truncating at the pane edge; every wrapped line keeps
                    // the button index for hit-testing.
                    for (chunk_at, chunk) in wrap_text(&item.label, avail).into_iter().enumerate() {
                        let indent = if chunk_at == 0 {
                            prefix.clone()
                        } else {
                            " ".repeat(prefix.chars().count())
                        };
                        let text = ratatui::text::Line::from(format!("{indent}{chunk}"));
                        out.push((EntryRole::Info, text, false, Some(position), None, None));
                    }
                }
            }
        }
        out
    }

    /// One Thinking summary for a turn, followed by its bodies when opened or
    /// when the reasoning view asks for the tail. All phases in the turn fold
    /// here even when tool calls sat between them.
    fn push_thinking_group(&self, out: &mut Vec<VisualLine>, width: usize, indices: &[usize]) {
        let Some(&first) = indices.first() else {
            return;
        };
        let entries: Vec<&Entry> = indices
            .iter()
            .filter_map(|&i| self.entries.get(i))
            .collect();
        if entries.is_empty() {
            return;
        }
        let open = self.detail_mode == DetailMode::Verbose || self.thinking_group_open(first);
        let live_index = indices
            .iter()
            .copied()
            .rev()
            .find(|&i| self.entries[i].live);
        let live = live_index.is_some();
        let representative = live_index.unwrap_or(first);
        let phases = indices.len();
        let now = crate::session::now_ms();
        let total_ms: i64 = indices
            .iter()
            .map(|&i| {
                let entry = &self.entries[i];
                entry.duration_ms.unwrap_or_else(|| {
                    if entry.live {
                        now.saturating_sub(entry.at_ms).max(0)
                    } else {
                        0
                    }
                })
            })
            .sum();
        // Auto shows the live three-line tail while thinking streams, then
        // collapses to the one-line header once the phase settles.
        let body_shown = open
            || self.thinking_view == ThinkingView::Always
            || (self.thinking_view == ThinkingView::Auto && live);
        let header =
            self.thinking_group_header(&entries, width, body_shown, total_ms, live, phases);
        out.push((
            EntryRole::Thinking,
            ratatui::text::Line::from(header),
            true,
            None,
            Some(representative),
            Some(DetailTarget::ThinkingGroup(first)),
        ));
        if !body_shown {
            return;
        }
        for &i in indices {
            let entry = &self.entries[i];
            if entry.text.trim().is_empty() {
                continue;
            }
            let wrapped = crate::tui::markdown::lines(&entry.text, width.saturating_sub(2));
            if open {
                for line in wrapped {
                    out.push((EntryRole::Thinking, line, false, None, Some(i), None));
                }
            } else {
                let tail = &wrapped[wrapped.len().saturating_sub(3)..];
                for line in tail {
                    out.push((
                        EntryRole::Thinking,
                        line.clone(),
                        false,
                        None,
                        Some(i),
                        None,
                    ));
                }
            }
        }
    }

    /// Focus mode's single activity line for a turn: counts only, with the
    /// answer left in front. Clicking it returns to the Ledger and opens the
    /// group it names.
    fn push_focus_group(&self, out: &mut Vec<VisualLine>, width: usize, index: usize) {
        let thinking = self.turn_group_indices(index, TurnGroupKind::Thinking);
        let work = self.turn_group_indices(index, TurnGroupKind::Work);
        let work_entries: Vec<&Entry> = work.iter().filter_map(|&i| self.entries.get(i)).collect();
        let live_work = work
            .iter()
            .copied()
            .rev()
            .find(|&i| self.entries[i].role == EntryRole::Tool);
        let live_think = thinking
            .iter()
            .copied()
            .rev()
            .find(|&i| self.entries[i].live);
        let failed = work_entries
            .iter()
            .filter(|entry| entry.role == EntryRole::ToolFailed)
            .count();
        let interrupted = work_entries
            .iter()
            .filter(|entry| entry.role == EntryRole::ToolInterrupted)
            .count();
        let mut text = if !work_entries.is_empty() {
            work_group_summary(&work_entries, width, live_work.map(|i| &self.entries[i]))
        } else if live_think.is_some() {
            "Working · reasoning".to_string()
        } else {
            format!(
                "Thought · {} {}",
                thinking.len().max(1),
                plural(thinking.len().max(1), "phase")
            )
        };
        if !work_entries.is_empty() && !thinking.is_empty() && live_work.is_none() {
            text.push_str(&format!(
                " · {} {}",
                thinking.len(),
                plural(thinking.len(), "thought")
            ));
        }
        let text = crate::output::ellipsize(&text, width);
        let role = if live_work.is_some() {
            EntryRole::Tool
        } else if live_think.is_some() {
            EntryRole::Thinking
        } else if failed > 0 {
            EntryRole::ToolFailed
        } else if interrupted > 0 {
            EntryRole::ToolInterrupted
        } else if !work_entries.is_empty() {
            EntryRole::ToolDone
        } else {
            EntryRole::Thinking
        };
        let representative = work
            .first()
            .copied()
            .or_else(|| thinking.first().copied())
            .unwrap_or(index);
        let target = if work.is_empty() {
            DetailTarget::ThinkingGroup(representative)
        } else {
            DetailTarget::WorkGroup(representative)
        };
        out.push((
            role,
            ratatui::text::Line::from(text),
            true,
            None,
            Some(representative),
            Some(target),
        ));
    }

    /// One Work summary for a turn, followed by the call rows/cards in the
    /// order they ran when opened.
    fn push_work_group(&self, out: &mut Vec<VisualLine>, width: usize, indices: &[usize]) {
        let Some(&first) = indices.first() else {
            return;
        };
        let entries: Vec<&Entry> = indices
            .iter()
            .filter_map(|&i| self.entries.get(i))
            .collect();
        if entries.is_empty() {
            return;
        }
        let open = self.detail_mode == DetailMode::Verbose || self.work_group_open(first);
        let live_index = indices
            .iter()
            .copied()
            .rev()
            .find(|&i| self.entries[i].role == EntryRole::Tool);
        let live = live_index.is_some();
        let representative = live_index.unwrap_or(first);
        let failed = entries
            .iter()
            .filter(|entry| entry.role == EntryRole::ToolFailed)
            .count();
        let interrupted = entries
            .iter()
            .filter(|entry| entry.role == EntryRole::ToolInterrupted)
            .count();
        let role = if live {
            EntryRole::Tool
        } else if failed > 0 {
            EntryRole::ToolFailed
        } else if interrupted > 0 {
            EntryRole::ToolInterrupted
        } else {
            EntryRole::ToolDone
        };
        let live_entry = live_index.map(|i| &self.entries[i]);
        let summary = work_group_summary(&entries, width, live_entry);
        out.push((
            role,
            ratatui::text::Line::from(summary),
            true,
            None,
            Some(representative),
            Some(DetailTarget::WorkGroup(first)),
        ));
        if !open {
            return;
        }
        let tokens = crate::tui::theme::tokens();
        let plain = self.screen_reader == ScreenReaderMode::Plain
            || tokens.accent == ratatui::style::Color::Reset;
        let mut read_count = 0usize;
        for &i in indices {
            let entry = &self.entries[i];
            if self.tool_cards
                && matches!(entry.role, EntryRole::ToolDone | EntryRole::ToolFailed)
                && let Some(card) = &entry.card
            {
                let lines: Vec<ratatui::text::Line<'static>> = match card {
                    ToolCard::Read { items } => {
                        let lines = crate::tui::tool_card::render_read_exhibits_from(
                            items, read_count, width, &tokens, plain,
                        );
                        read_count += items.len();
                        lines
                    }
                    _ => {
                        let history = card.path().map_or_else(Vec::new, |path| {
                            crate::tui::tool_card::history_before(&self.entries, i, path)
                        });
                        let expanded = self.expanded_tools.contains(&i);
                        let fold = self.fold_pos.get(&i).copied().unwrap_or(1.0);
                        crate::tui::tool_card::render_card(
                            card, width, expanded, fold, &history, &tokens, plain,
                        )
                    }
                };
                for (position, line) in lines.into_iter().enumerate() {
                    out.push((entry.role, line, position == 0, None, Some(i), None));
                }
                continue;
            }
            let text = if entry.text.is_empty() {
                live_call_label(entry)
            } else {
                entry.text.clone()
            };
            out.push((
                entry.role,
                ratatui::text::Line::from(text),
                true,
                None,
                Some(i),
                None,
            ));
            if entry.expanded
                && let Some(detail) = &entry.tool_detail
            {
                for line in crate::tui::markdown::lines(detail, width.saturating_sub(2)) {
                    out.push((entry.role, line, false, None, Some(i), None));
                }
            }
        }
    }

    fn cursor_byte(&self) -> usize {
        self.input
            .char_indices()
            .nth(self.cursor)
            .map(|(index, _)| index)
            .unwrap_or(self.input.len())
    }

    /// The `@…` slice before the cursor, with character indices.
    ///
    /// A `/` command owns the dropdown, so an `@` inside one is not a mention.
    /// Whitespace inside the token ends it: `@foo bar@` has no live mention at
    /// the cursor, and treating the second `@` as one would swallow the prose.
    fn mention_prefix(&self) -> Option<(usize, String, usize)> {
        let chars: Vec<char> = self.input.chars().collect();
        let end = self.cursor.min(chars.len());
        if chars.first() == Some(&'/') {
            return None;
        }
        let start = (0..end).rev().find(|index| chars[*index] == '@')?;
        let prefix: String = chars[start..end].iter().collect();
        if prefix.chars().skip(1).any(char::is_whitespace) {
            return None;
        }
        Some((start, prefix, end))
    }

    fn sync_completion_flags(&mut self) {
        self.completion.active = self.mentions.is_open();
        if !self.completion.active {
            self.completion.matches.clear();
            self.completion.index = 0;
        }
    }

    /// Re-derive the unified `@` picker from the prompt and the cursor.
    ///
    /// Called from `sync_slash`, which the composer runs after every edit, so
    /// typing `@` opens the list and each further character filters all three
    /// groups. An unchanged prefix keeps the current highlight: typing a letter
    /// is not a request to jump back to the first row of a filtered list.
    pub fn sync_mentions(&mut self, workspace_root: &Path) {
        let Some((start, prefix, end)) = self.mention_prefix() else {
            self.mentions.close();
            self.mentions.suppressed = None;
            self.sync_completion_flags();
            return;
        };

        // Once a mention has been inserted, keep the list shut until the person
        // starts a genuinely new token. Otherwise accepting `@ski` would leave
        // `@skill:agent-reach` on the line and re-open the picker over it.
        if let Some(accepted) = self.mentions.suppressed.clone() {
            if prefix.starts_with(&accepted) {
                self.mentions.active = false;
                self.mentions.rows.clear();
                self.sync_completion_flags();
                return;
            }
            self.mentions.suppressed = None;
        }

        let root_changed = self.completion.workspace_root != workspace_root;
        if self.mentions.active
            && self.mentions.prefix == prefix
            && self.mentions.end == end
            && !root_changed
        {
            self.sync_completion_flags();
            return;
        }

        let query = prefix.strip_prefix('@').unwrap_or(&prefix);
        let rows = build_mention_rows(self, workspace_root, query);
        self.mentions.active = true;
        self.mentions.prefix = prefix.clone();
        self.mentions.start = start;
        self.mentions.end = end;
        self.mentions.rows = rows;
        self.mentions.selected = 0;
        self.mentions.cycled = false;

        // The older path-completion state stays a truthful projection of the
        // file rows, so callers that still read it see the same matches.
        self.completion.prefix = prefix;
        self.completion.cursor_at_start = end;
        self.completion.workspace_root = workspace_root.to_path_buf();
        self.completion.matches = self
            .mentions
            .rows
            .iter()
            .filter(|row| row.enabled && row.kind == MentionKind::File)
            .filter_map(|row| row.name.strip_prefix('@').map(PathBuf::from))
            .collect();
        self.sync_completion_flags();
    }

    /// Tab on an `@` prefix walks the picker. The picked token goes in on
    /// Enter (or `take_input`), never on the completion key itself.
    pub fn complete_path(&mut self, workspace_root: &Path) {
        self.completion.workspace_root = workspace_root.to_path_buf();
        self.sync_mentions(workspace_root);
        if self.mentions.is_open() {
            self.mentions.select_relative(1);
        }
    }

    /// Insert the highlighted mention, preserving the text on both sides of
    /// the `@` and leaving the cursor just past the inserted token.
    pub fn accept_mention(&mut self) -> Option<String> {
        if !self.mentions.is_open() {
            return None;
        }
        let row = self
            .mentions
            .rows
            .get(self.mentions.selected_index())?
            .clone();
        if !row.enabled {
            return None;
        }
        let (start, end) = (self.mentions.start, self.mentions.end);
        let chars: Vec<char> = self.input.chars().collect();
        if start > end || end > chars.len() {
            return None;
        }
        let mut next: String = chars[..start].iter().collect();
        next.push_str(&row.token);
        next.extend(chars[end..].iter());
        self.input = next;
        self.cursor = start + row.token.chars().count();
        self.mentions.suppressed = Some(self.mentions.prefix.clone());
        self.mentions.close();
        self.sync_completion_flags();
        Some(row.token)
    }

    /// Cancel completion (e.g., on Esc or other key).
    /// Whether esc belongs to the pending sign-in rather than the prompt.
    ///
    /// esc already means "cancel what is in front of me" everywhere in this
    /// screen, so a wait for approval is its case too — but only where nothing
    /// else claims it. A running turn, a half-typed line, an open brief or a
    /// completion all answer to esc first; while any of them is in play the
    /// footer names `/login` instead, which cancels in every one of those states.
    pub fn esc_cancels_signin(&self) -> bool {
        self.login_busy
            && !self.busy
            && self.input.is_empty()
            && !self.home_showing()
            && !self.completion.active
            && !self.slash.is_open()
    }

    pub fn cancel_completion(&mut self) {
        if self.completion.active {
            // The picker never edits the line while it is open, so this only
            // rewrites the prefix the person already typed. Keep the workspace
            // root: the next `sync_slash` still needs it to find files.
            let input_chars: Vec<char> = self.input.chars().collect();
            let start = self.completion.cursor_at_start - self.completion.prefix.chars().count();
            let end = self.completion.cursor_at_start;
            if start <= end && end <= input_chars.len() {
                let mut new_input: String = input_chars[..start].iter().collect();
                new_input.push_str(&self.completion.prefix);
                new_input.extend(input_chars[end..].iter());
                self.input = new_input;
                self.cursor = self.completion.cursor_at_start;
            }
            self.completion.active = false;
            self.completion.matches.clear();
            self.completion.index = 0;
        }
        // The @ picker is deliberately not closed here. The composer calls this
        // before Up/Down (which move its highlight) and before backspace/cursor
        // moves (where the next `sync_slash` re-derives it from the new line).
    }

    /// Re-derive the `/` dropdown and the `@` picker from the line being edited.
    ///
    /// Both are functions of the prompt, not separate modes: every edit
    /// recomputes them, so no state can disagree with what is on screen.
    pub fn sync_slash(&mut self) {
        let root = if self.completion.workspace_root.as_os_str().is_empty() {
            std::env::current_dir().unwrap_or_default()
        } else {
            self.completion.workspace_root.clone()
        };
        // Path-argument completion follows the session root (which `/cd`
        // moves), not the process cwd it launched from.
        self.slash.set_workspace_root(&root);
        self.slash.sync(&self.input, self.cursor);
        self.sync_mentions(&root);
    }
}

/// Break text into lines of at most `width` characters.
///
/// Greedy on spaces, because a transcript that breaks mid-word reads worse than
/// one that leaves a ragged edge; a single word longer than the pane is split
/// hard so it can never overflow and hide the rest of the line.
/// Columns a transcript row spends on its glyph, before any text.
pub const GUTTER: usize = 2;

pub fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        if paragraph.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut line = String::new();
        let mut line_len = 0usize;
        for word in paragraph.split(' ') {
            let word_len = word.chars().count();
            if line_len == 0 {
                if word_len <= width {
                    line.push_str(word);
                    line_len = word_len;
                } else {
                    let mut chunks = chunk_chars(word, width).into_iter().peekable();
                    while let Some(chunk) = chunks.next() {
                        if chunks.peek().is_some() {
                            out.push(chunk);
                        } else {
                            line_len = chunk.chars().count();
                            line = chunk;
                        }
                    }
                }
            } else if line_len + 1 + word_len <= width {
                line.push(' ');
                line.push_str(word);
                line_len += 1 + word_len;
            } else {
                out.push(std::mem::take(&mut line));
                if word_len <= width {
                    line.push_str(word);
                    line_len = word_len;
                } else {
                    let mut chunks = chunk_chars(word, width).into_iter().peekable();
                    line_len = 0;
                    while let Some(chunk) = chunks.next() {
                        if chunks.peek().is_some() {
                            out.push(chunk);
                        } else {
                            line_len = chunk.chars().count();
                            line = chunk;
                        }
                    }
                }
            }
        }
        if !line.is_empty() || line_len > 0 {
            out.push(line);
        }
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn chunk_chars(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        current.push(ch);
        if current.chars().count() == width {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// Whether a head names a real CLI verb with no inline session implementation.
///
/// The registry is the single source of truth, so a newly added hidden verb is
/// reachable from the session without editing a second list. `/session` is the
/// deliberate exception: `/sessions` is the one surface for conversations.
fn is_registered_verb_head(head: &str) -> bool {
    static HEADS: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
    HEADS
        .get_or_init(|| {
            memnoth_command::build_p0_registry()
                .build()
                .all()
                .filter_map(|spec| spec.cli_path.first().cloned())
                .filter(|name| name != "session")
                .collect()
        })
        .contains(head)
}

/// Required argument placeholders for a registered CLI head, from the registry
/// row. The bare head is what the session parser sees; the required parameters
/// are what the person has not supplied yet.
fn required_arguments_for_head(head: &str) -> Vec<String> {
    static REQUIRED: std::sync::OnceLock<BTreeMap<String, Vec<String>>> =
        std::sync::OnceLock::new();
    let required = REQUIRED.get_or_init(|| {
        let registry = memnoth_command::build_p0_registry().build();
        let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for spec in registry.all() {
            let Some(first) = spec.cli_path.first() else {
                continue;
            };
            let placeholders: Vec<String> = spec
                .slash
                .params
                .iter()
                .filter(|param| param.required && !param.hidden)
                .map(|param| format!("<{}>", param.name))
                .collect();
            if placeholders.is_empty() {
                continue;
            }
            match map.entry(first.clone()) {
                std::collections::btree_map::Entry::Occupied(mut slot) => {
                    // A row whose whole CLI path is this head names what the
                    // bare head is missing better than a subcommand row does.
                    if spec.cli_path.len() == 1 {
                        slot.insert(placeholders);
                    }
                }
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert(placeholders);
                }
            }
        }
        map
    });
    required.get(head).cloned().unwrap_or_default()
}

/// The transcript pointer for a registered verb the session line could not
/// build. Names the required arguments from the registry when it can, so the
/// answer says what is missing instead of only pointing at a terminal.
pub(crate) fn terminal_verb_message(verb: &str) -> String {
    let missing = required_arguments_for_head(verb);
    if missing.is_empty() {
        return format!(
            "`mn {verb}` could not be run from that line — run it in a terminal:\n  memnoth {verb} …"
        );
    }
    let args = missing.join(" ");
    format!("`mn {verb}` needs {args} — run it in a terminal:\n  memnoth {verb} {args}")
}

/// One matching pair of surrounding quotes, removed.
fn strip_one_quote_layer(text: &str) -> &str {
    let bytes = text.as_bytes();
    if bytes.len() >= 2 {
        let (first, last) = (bytes[0], bytes[bytes.len() - 1]);
        if (first == b'\'' || first == b'"') && first == last {
            return &text[1..text.len() - 1];
        }
    }
    text
}

/// Build a registered verb the session has no inline arm for, through the
/// same clap tree `mn <verb> ...` parses on the command line.
///
/// Two argv shapes are tried, in order: the typed words, which is what
/// flag-style verbs (`/team-pack build --name …`) need; and the whole
/// remainder as one argument, which is what a JSON verb typed with spaces
/// (`/ambient-consent {"action": "list"}`) needs — word-splitting would
/// hand clap two positionals and refuse it. One matching quote layer is
/// stripped from the single-argument shape, so the shell habit of quoting
/// the JSON survives typing it here.
///
/// The parse runs on a 32 MiB-stack thread, like the startup parses in
/// `crate`: building the whole clap tree can overflow a small test or UI
/// stack, and a failure to spawn or a panic there reads as "does not
/// parse", never as a crash of the session. `try_parse_from` never prints
/// or exits, so a `--help` typed in the session is just a failed parse.
fn cli_fallback_verb(head: &str, args: &[String], remainder: &str) -> Option<Verb> {
    let mut candidates: Vec<Vec<String>> = Vec::new();
    let mut word_split = vec!["mn".to_string(), head.to_string()];
    word_split.extend(args.iter().cloned());
    candidates.push(word_split);
    if !remainder.is_empty() {
        let joined = vec![
            "mn".to_string(),
            head.to_string(),
            strip_one_quote_layer(remainder).to_string(),
        ];
        if candidates.first() != Some(&joined) {
            candidates.push(joined);
        }
    }
    std::thread::Builder::new()
        .name("tui-cli-fallback".to_string())
        .stack_size(32 * 1024 * 1024)
        .spawn(move || {
            use clap::Parser;
            candidates.into_iter().find_map(|argv| {
                let verb = crate::cli::Cli::try_parse_from(argv).ok()?.verb?;
                // Verbs that own the screen or never return already have
                // inline arms answering them as `Info` (serve, watch, acp,
                // the session picker). The fallback must never park one on
                // the verb worker, where it would hold the one verb slot
                // until the session is quit.
                let terminal_bound = matches!(
                    verb,
                    Verb::Serve(_) | Verb::Watch(_) | Verb::Acp(_) | Verb::Session(_)
                );
                (!terminal_bound).then_some(verb)
            })
        })
        .ok()?
        .join()
        .ok()?
}

/// Parse one submitted line.
pub fn parse_line(raw: &str) -> Parsed {
    parse_line_inner(raw, true)
}

/// The parser without the "did you mean" suggestion.
///
/// The suggestion reads the command projection, and building that projection
/// asks this parser whether each row runs. Going through the full parser from
/// the builder re-enters the projection while it is still initialising and
/// deadlocks — the hang that used to freeze every `App::new` in a test.
pub(crate) fn parse_line_quietly(raw: &str) -> Parsed {
    parse_line_inner(raw, false)
}

/// The parser itself. `suggest` is false only while the projection is built.
fn parse_line_inner(raw: &str, suggest: bool) -> Parsed {
    let line = raw.trim();
    if line.is_empty() {
        return Parsed::Empty;
    }
    if line == ":q" || line == ":quit" {
        return Parsed::Quit;
    }
    // !cmd: shell passthrough
    if let Some(cmd) = line.strip_prefix('!') {
        return Parsed::Shell(cmd.trim().to_string());
    }
    if !line.starts_with('/') {
        return Parsed::Ask(line.split_whitespace().map(str::to_string).collect());
    }

    let mut words = line[1..].split_whitespace();
    let Some(head) = words.next() else {
        return Parsed::Unknown("empty command — type /help".to_string());
    };
    let args: Vec<String> = words.map(str::to_string).collect();
    match head {
        "help" | "?" => Parsed::Help,
        "quit" | "exit" | "q" => Parsed::Quit,
        "clear" => Parsed::Clear,
        "home" => Parsed::Home,
        // `/new chat-3` names the conversation; `/new` takes the next free name.
        // One word for the thing every agent CLI has: start over without
        // leaving, and without losing what you just said.
        "new" => Parsed::NewChat(args.first().cloned()),
        // `/resume` is the name the other tools use for this list. An alias
        // costs one line and keeps muscle memory working.
        "sessions" | "resume" => Parsed::Sessions,
        // `/model` was a second, mock copy of the same browser. One name is an
        // alias now, so both spellings open the surface that actually works.
        "model" | "models" => Parsed::ModelsOverlay,
        "mcps" => Parsed::McpsOverlay,
        "live" => Parsed::LiveOverlay,
        // `/cd` and `/pwd` are user-only session verbs, never model tools.
        // Joining the arguments keeps paths with spaces intact.
        "cd" => Parsed::Run(Verb::Cd(CdArgs {
            path: (!args.is_empty()).then(|| args.join(" ")),
        })),
        "pwd" => Parsed::Run(Verb::Pwd(PwdArgs {})),
        "tasks" => parse_tasks(&args),
        "connect" => Parsed::ConnectOverlay,
        "login" => Parsed::Login,
        "logout" => Parsed::Logout,
        // The command line's `whoami`, through the same verb: one answer about
        // this machine's account, so the two doors cannot describe it two ways.
        "whoami" => Parsed::Run(Verb::Auth(AuthArgs {
            action: AuthCommand::Whoami(WhoamiArgs {}),
        })),
        "search" => {
            if args.is_empty() {
                Parsed::SearchOverlay
            } else {
                Parsed::Search(args)
            }
        }
        "usage" if args.is_empty() => Parsed::UsageReport { json: false },
        "usage" if args.len() == 1 && args[0] == "--json" => Parsed::UsageReport { json: true },
        "usage" => Parsed::Usage("usage: /usage [--json]".to_string()),
        "diff" => Parsed::DiffOverlay,
        "rewind" => Parsed::RewindOverlay,
        "context" => Parsed::ContextOverlay,
        "checkpoints" => Parsed::CheckpointsOverlay,
        // The screen-backed receipt verbs: bare opens the picker (sessions for
        // context-verify, workspace files for exit-ramp); a typed path runs the
        // same verifier/import the terminal verb runs and shows its report.
        "context-verify" => {
            let (flags, positionals) = split_flags(&args);
            let turn = match flags.get("turn") {
                Some(value) => match value.parse::<usize>() {
                    Ok(turn) => Some(turn),
                    Err(_) => {
                        return Parsed::Usage(
                            "usage: /context-verify [<session>] [--turn N]".to_string(),
                        );
                    }
                },
                None => None,
            };
            let path = (!positionals.is_empty())
                .then(|| PathBuf::from(strip_one_quote_layer(&positionals.join(" "))));
            Parsed::ContextVerifyOverlay { path, turn }
        }
        "exit-ramp" => {
            let (_, positionals) = split_flags(&args);
            let path = (!positionals.is_empty())
                .then(|| PathBuf::from(strip_one_quote_layer(&positionals.join(" "))));
            Parsed::ExitRampOverlay { path }
        }
        // The JSON surfaces join every remaining word: the argument is one
        // JSON value typed with spaces, and the overlay strips one
        // surrounding quote layer before parsing it.
        "dreaming" => Parsed::ReviewOverlay(
            crate::tui::overlays::ReviewTab::Dreams,
            (!args.is_empty()).then(|| args.join(" ")),
        ),
        "inbox" => {
            use crate::tui::overlays::ReviewTab;
            // `/inbox [<tab>] [<json>]`: an exact tab word is consumed,
            // anything else is the Memories tab's JSON as typed.
            let (tab, rest): (ReviewTab, &[String]) = match args.first().map(String::as_str) {
                Some("memories") => (ReviewTab::Memories, &args[1..]),
                Some("dreams" | "drafts") => (ReviewTab::Dreams, &args[1..]),
                Some("consents") => (ReviewTab::Consents, &args[1..]),
                _ => (ReviewTab::Memories, &args[..]),
            };
            Parsed::ReviewOverlay(tab, (!rest.is_empty()).then(|| rest.join(" ")))
        }
        "mission" | "mission-board" => {
            Parsed::MissionOverlay((!args.is_empty()).then(|| args.join(" ")))
        }
        "permissions" => Parsed::PermissionsOverlay,
        "feedback" => Parsed::FeedbackOverlay,
        "issue" | "bug" => Parsed::IssueOverlay,
        "doctor" => Parsed::Run(Verb::Doctor(DoctorArgs {
            bundle: None,
            fix: false,
            yes: false,
            dry_run: false,
        })),
        "drift" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Drift(DriftArgs {
                since: flags.get("since").cloned(),
            }))
        }
        "simulate" => {
            let (_, positional) = split_flags(&args);
            if positional.is_empty() {
                return Parsed::Usage("usage: /simulate <change>".to_string());
            }
            Parsed::Run(Verb::Simulate(SimulateArgs {
                change: positional.join(" "),
            }))
        }
        "lineage" => {
            let (flags, positional) = split_flags(&args);
            if positional.is_empty() {
                return Parsed::Usage("usage: /lineage <entity> [--depth N]".to_string());
            }
            Parsed::Run(Verb::Lineage(LineageArgs {
                entity: positional[0].clone(),
                depth: flags
                    .get("depth")
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(3),
            }))
        }
        "why" => {
            let (flags, positional) = split_flags(&args);
            if positional.is_empty() {
                return Parsed::Usage("usage: /why <symbol> [--at WHEN]".to_string());
            }
            Parsed::Run(Verb::Why(WhyArgs {
                symbol: positional.join(" "),
                at: flags.get("at").cloned(),
            }))
        }
        "impact" => {
            let (flags, positional) = split_flags(&args);
            if positional.is_empty() {
                return Parsed::Usage("usage: /impact <symbol> [--depth N]".to_string());
            }
            Parsed::Run(Verb::Impact(ImpactArgs {
                symbol: positional.join(" "),
                depth: flags
                    .get("depth")
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(2),
                diff: flags.contains_key("diff"),
            }))
        }
        // One hidden verb, projected from the one registry row. It runs through
        // the ordinary `Parsed::Run` door, so no second command list and no new
        // Parsed variant (which would need a second dispatcher) is introduced.
        "evidence" => {
            let (_, positional) = split_flags(&args);
            // Bare `/evidence` opens the surface empty: the overlay names
            // the missing subject on screen rather than refusing the line,
            // because the five pages still state what composes them.
            Parsed::Run(Verb::Evidence(crate::cli::EvidenceArgs {
                subject: positional.join(" "),
            }))
        }
        "plan" => {
            let (flags, positional) = split_flags(&args);
            // `/plan step <text>` appends a step; anything else names the
            // session and shows the artifact.
            let (name, step) = match positional.first().map(String::as_str) {
                Some("step") => (None, Some(positional[1..].join(" "))),
                Some(_) => (Some(positional.join(" ")), None),
                None => (None, None),
            };
            Parsed::Run(Verb::Plan(PlanArgs {
                name,
                step,
                enable: false,
                disable: false,
                json: flags.contains_key("json"),
            }))
        }
        "goal" => {
            let (_flags, positional) = split_flags(&args);
            if positional.is_empty() {
                Parsed::Run(Verb::Goal(GoalArgs { condition: None }))
            } else {
                Parsed::Run(Verb::Goal(GoalArgs {
                    condition: Some(positional.join(" ")),
                }))
            }
        }
        "checkpoint" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Checkpoint(CheckpointArgs {
                name: flags.get("name").cloned(),
            }))
        }
        "undo" => Parsed::Run(Verb::Undo),
        "redo" => Parsed::Run(Verb::Redo),
        "delegate" => {
            let (_, positional) = split_flags(&args);
            if positional.len() < 2 {
                return Parsed::Usage("usage: /delegate <name> <task>".to_string());
            }
            Parsed::Run(Verb::Delegate(DelegateArgs {
                name: positional[0].clone(),
                task: positional[1..].join(" "),
            }))
        }
        "merge" => {
            let (_, positional) = split_flags(&args);
            if positional.is_empty() {
                return Parsed::Usage("usage: /merge <branch>".to_string());
            }
            Parsed::Run(Verb::Merge(MergeArgs {
                branch: positional.join(" "),
            }))
        }
        "handoff" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Handoff(HandoffTopArgs {
                path: flags.get("path").cloned(),
            }))
        }
        "compact" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Compact(CompactArgs {
                focus: flags.get("focus").cloned(),
            }))
        }
        "btw" => {
            let (_, positional) = split_flags(&args);
            if positional.is_empty() {
                return Parsed::Usage("usage: /btw <question>".to_string());
            }
            Parsed::Run(Verb::Btw(BtwArgs {
                question: positional.join(" "),
            }))
        }
        "recap" => Parsed::Run(Verb::Recap),
        "export" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Export(ExportArgs {
                path: flags.get("path").cloned(),
            }))
        }
        "import" => parse_import(&args),
        "rename" => {
            let (_, positional) = split_flags(&args);
            if positional.is_empty() {
                return Parsed::Usage("usage: /rename <name>".to_string());
            }
            Parsed::Run(Verb::Rename(RenameArgs {
                name: positional.join(" "),
            }))
        }
        // `/keymap`, `/keymap set alt+d=surface: review`, `/keymap unset alt+d`,
        // `/keymap reset`. The words become the same flags the CLI parses, so a
        // chord rebound in a session is a chord rebound on the command line.
        "keymap" => {
            let mut parsed = KeymapArgs::default();
            let mut words = args.iter();
            while let Some(word) = words.next() {
                match word.as_str() {
                    "set" => {
                        if let Some(spec) = words.next() {
                            parsed.set = Some(spec.clone());
                        }
                    }
                    "unset" => parsed.unset = words.next().cloned(),
                    "reset" => parsed.reset = true,
                    _ => {}
                }
            }
            Parsed::Run(Verb::Keymap(parsed))
        }
        "onboarding" => Parsed::Onboarding,
        "brief" => Parsed::Run(Verb::Brief),
        "acp" => Parsed::Info(
            "`memnoth acp` runs the ACP server until interrupted — run it in another terminal"
                .to_string(),
        ),
        "kg" => match args.first().map(String::as_str) {
            // Both run until interrupted. In a session that would freeze the
            // screen with no way back to the prompt, so name the shell command
            // instead of pretending the verb does not exist.
            Some("watch") => Parsed::Info(
                "`memnoth kg watch` runs until interrupted — run it in another terminal"
                    .to_string(),
            ),
            Some("serve") => Parsed::Info(
                "`memnoth kg serve` runs an HTTP server — run it in another terminal".to_string(),
            ),
            _ => parse_kg(&args),
        },
        // `/stats` is the machine's own observability page: vault, graph and
        // MCP activity. Billing stays at `/billing`, where invoices and limits
        // live; this is not a second money surface.
        "stats" => Parsed::StatsOverlay,
        "vault" => parse_vault(&args),
        "mcp" => parse_mcp(&args),
        // `/update` runs the same verb `mn update` parses: one implementation,
        // two doors. Progress arrives as the verb's answer rather than as
        // stdout, because this screen owns the terminal while it runs.
        "update" => {
            let (flags, words) = split_flags(&args);
            Parsed::Run(Verb::Update(crate::cli::UpdateArgs {
                check: flags.contains_key("check") || words.iter().any(|word| word == "check"),
                channel: flags.get("channel").cloned(),
                version: flags.get("version").cloned(),
                no_verify: flags.contains_key("no-verify")
                    || words.iter().any(|word| word == "no-verify"),
                rollback: flags.contains_key("rollback")
                    || words.iter().any(|word| word == "rollback"),
                list: flags.contains_key("list") || words.iter().any(|word| word == "list"),
                history: flags.contains_key("history")
                    || words.iter().any(|word| word == "history"),
            }))
        }
        "sync" => {
            let (flags, _) = split_flags(&args);
            if flags.contains_key("watch") {
                Parsed::Info(
                    "`memnoth cloud sync --watch` runs until interrupted — run it in another terminal"
                        .to_string(),
                )
            } else {
                Parsed::Run(Verb::Cloud(CloudArgs {
                    action: CloudCommand::Sync(SyncArgs {
                        dry_run: flags.contains_key("dry-run"),
                        watch: false,
                        json: false,
                    }),
                }))
            }
        }
        "palette" => Parsed::PaletteOverlay,
        "commands" => Parsed::CommandsOverlay,
        "projects" => parse_projects(&args),
        "keys" => parse_keys(&args),
        "org" => parse_org(&args),
        "team" => parse_local_team(&args),
        "teams" => parse_teams(&args),
        "worktree" => parse_worktree(&args),
        "batch" => parse_batch(&args),
        "parallel" => parse_parallel(&args),
        "automation" => parse_automation(&args),
        "commit-msg" => {
            // Hidden CLI verb installed as the Git hook. It still resolves here
            // so every registry row remains reachable from the session parser.
            let (flags, positional) = split_flags(&args);
            let file = flags
                .get("file")
                .or_else(|| positional.first())
                .map(PathBuf::from)
                .unwrap_or_default();
            Parsed::Run(Verb::CommitMsg(crate::cli::CommitMsgArgs {
                file,
                strict: flags.contains_key("strict"),
                json: false,
            }))
        }
        "docs" => parse_docs(&args),
        "serve" => match parse_serve(&args) {
            Parsed::Run(Verb::Serve(serve)) => Parsed::Info(format!(
                "the editor server belongs in its own terminal — run: memnoth serve --host {} --port {}",
                serve.host, serve.port
            )),
            other => other,
        },
        "watch" => match parse_watch(&args) {
            // `--once` is finite, so it can run here without freezing the session.
            Parsed::Run(Verb::Watch(watch)) if watch.once => Parsed::Run(Verb::Watch(watch)),
            Parsed::Run(Verb::Watch(watch)) => Parsed::Info(format!(
                "watching runs until interrupted — run: memnoth watch --debounce {}",
                watch.debounce
            )),
            other => other,
        },
        "init" => Parsed::Init,
        "memory" => {
            if args.is_empty() {
                // Bare `/memory` browses what the vault believes now;
                // `/memory <args>` keeps the status answer it always gave.
                Parsed::MemoryOverlay
            } else {
                Parsed::Memory
            }
        }
        "theme" | "themes" | "set-theme" => {
            if args.is_empty() {
                // Bare /theme opens the live preview picker.
                Parsed::ThemePicker
            } else {
                // Join the arguments so a multi-word picker label copied from
                // the overlay (`/theme Catppuccin Mocha`) works as well as an
                // id (`/theme catppuccin-mocha`).
                let requested = args.join(" ");
                if let Some(palette) = crate::tui::theme::Palette::parse_id(&requested) {
                    // A concrete palette id applies directly, so `/theme kanagawa`
                    // is a command rather than a picker that ignores the argument.
                    Parsed::ThemePalette(palette)
                } else {
                    Parsed::Unknown(format!(
                        "unknown theme: {requested} — run /theme to pick from {}",
                        crate::tui::theme::Palette::all()
                            .iter()
                            .map(|palette| palette.id())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                }
            }
        }
        "screen-reader" | "set-screen-reader" => {
            if args.is_empty() {
                Parsed::Usage("usage: /screen-reader <off|plain>".to_string())
            } else {
                match args[0].as_str() {
                    "off" => Parsed::Run(Verb::SetScreenReader(
                        crate::tui::app::ScreenReaderMode::Off,
                    )),
                    "plain" => Parsed::Run(Verb::SetScreenReader(
                        crate::tui::app::ScreenReaderMode::Plain,
                    )),
                    other => Parsed::Unknown(format!(
                        "unknown screen reader mode: {other} — use off or plain"
                    )),
                }
            }
        }
        "mode" => {
            if args.is_empty() {
                Parsed::Mode(None)
            } else {
                match crate::mode::Mode::parse(&args[0]) {
                    Ok(mode) => Parsed::Mode(Some(mode)),
                    Err(message) => Parsed::Unknown(message),
                }
            }
        }
        "autonomy" | "approvals" => {
            if args.is_empty() {
                Parsed::Autonomy(None)
            } else {
                match crate::mode::Autonomy::parse(&args[0]) {
                    Ok(level) => Parsed::Autonomy(Some(level)),
                    Err(message) => Parsed::Unknown(message),
                }
            }
        }
        "thinking" | "reasoning" => {
            if args.is_empty() {
                // Bare `/thinking` cycles; the confirmation row names the mode
                // it landed on, so the cycle never needs a second command to
                // explain itself.
                Parsed::Thinking(None)
            } else {
                match ThinkingView::parse(&args[0]) {
                    Ok(view) => Parsed::Thinking(Some(view)),
                    Err(message) => Parsed::Unknown(message),
                }
            }
        }
        "detail" | "focus" => {
            if head == "focus" && args.is_empty() {
                Parsed::Detail(Some(DetailMode::Focus))
            } else if args.is_empty() {
                Parsed::Detail(None)
            } else {
                match DetailMode::parse(&args[0]) {
                    Ok(mode) => Parsed::Detail(Some(mode)),
                    Err(message) => Parsed::Unknown(message),
                }
            }
        }
        "dossier" => {
            if args.is_empty() {
                Parsed::Dossier(None)
            } else {
                match args[0].to_ascii_lowercase().as_str() {
                    "on" | "true" | "yes" | "1" | "show" => Parsed::Dossier(Some(true)),
                    "off" | "false" | "no" | "0" | "hide" => Parsed::Dossier(Some(false)),
                    _ => Parsed::Usage("usage: /dossier [on|off]".to_string()),
                }
            }
        }
        "skill" | "skills" => parse_skill(&args),
        "sandbox" => {
            if args.is_empty() {
                Parsed::Usage("usage: /sandbox <test <cmd>|setup>".to_string())
            } else {
                match args[0].as_str() {
                    "test" => {
                        if args.len() < 2 {
                            Parsed::Usage("usage: /sandbox test <cmd>".to_string())
                        } else {
                            Parsed::Run(Verb::Sandbox(crate::cli::SandboxArgs {
                                command: crate::cli::SandboxCommand::Test {
                                    command: args[1..].join(" "),
                                },
                            }))
                        }
                    }
                    "setup" => Parsed::Run(Verb::Sandbox(crate::cli::SandboxArgs {
                        command: crate::cli::SandboxCommand::Setup,
                    })),
                    other => Parsed::Unknown(format!(
                        "unknown sandbox subcommand: {other} — use test <cmd> or setup"
                    )),
                }
            }
        }
        "budget" => Parsed::Run(Verb::Budget(crate::cli::BudgetArgs {})),
        "trust" => match args.first().map(String::as_str) {
            Some("list") => Parsed::Run(Verb::Trust(crate::cli::TrustArgs {
                action: crate::cli::TrustCommand::List,
            })),
            Some("forget") => match split_flags(&args[1..]).1.first() {
                Some(path) => Parsed::Run(Verb::Trust(crate::cli::TrustArgs {
                    action: crate::cli::TrustCommand::Forget(crate::cli::TrustForgetArgs {
                        path: path.clone(),
                    }),
                })),
                None => Parsed::Usage("usage: /trust forget <path>".to_string()),
            },
            _ => Parsed::Usage("usage: /trust <list|forget <path>>".to_string()),
        },
        "extension" => match args.first().map(String::as_str) {
            Some("list") => Parsed::Run(Verb::Extension(crate::cli::ExtensionArgs {
                action: crate::cli::ExtensionCommand::List(crate::cli::ExtensionListArgs {
                    json: split_flags(&args).0.contains_key("json"),
                }),
            })),
            Some("doctor") => Parsed::Run(Verb::Extension(crate::cli::ExtensionArgs {
                action: crate::cli::ExtensionCommand::Doctor(crate::cli::ExtensionDoctorArgs {
                    json: split_flags(&args).0.contains_key("json"),
                }),
            })),
            Some("new") => match split_flags(&args[1..]).1.first() {
                Some(path) => Parsed::Run(Verb::Extension(crate::cli::ExtensionArgs {
                    action: crate::cli::ExtensionCommand::New(crate::cli::ExtensionNewArgs {
                        path: path.clone(),
                    }),
                })),
                None => Parsed::Usage("usage: /extension new <path>".to_string()),
            },
            Some("uninstall") => match split_flags(&args[1..]).1.first() {
                Some(name) => Parsed::Run(Verb::Extension(crate::cli::ExtensionArgs {
                    action: crate::cli::ExtensionCommand::Uninstall(
                        crate::cli::ExtensionUninstallArgs { name: name.clone() },
                    ),
                })),
                None => Parsed::Usage("usage: /extension uninstall <name>".to_string()),
            },
            _ => Parsed::Usage(
                "usage: /extension <new <path>|list|uninstall <name>|doctor>".to_string(),
            ),
        },
        "ask" => parse_ask(&args),
        "auth" => parse_auth(&args),
        "config" => parse_config(&args),
        "cloud" => parse_cloud(&args),
        "billing" => parse_billing(&args),
        "privacy" => parse_privacy(&args),
        "telemetry" => parse_telemetry(&args),
        "audit" => parse_audit(&args),
        "receipt" => parse_receipt(&args),
        "bench" => parse_bench(&args),
        "agents" => parse_agents(&args),
        "completion" => parse_completion(&args),
        "version" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Version(VersionArgs {
                json: flags.contains_key("json"),
                components: flags.contains_key("components"),
            }))
        }
        "schema" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Schema(SchemaArgs {
                output: flags.get("path").map(PathBuf::from),
                check: flags.contains_key("check"),
            }))
        }
        "install" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Install(InstallArgs {
                force: flags.contains_key("force"),
            }))
        }
        "uninstall" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Uninstall(UninstallArgs {
                keep_state: flags.contains_key("keep-state"),
                yes: flags.contains_key("yes"),
                dry_run: flags.contains_key("dry-run"),
            }))
        }
        "open" => {
            let (flags, positionals) = split_flags(&args);
            match flags
                .get("page")
                .cloned()
                .or_else(|| positionals.first().cloned())
            {
                Some(page) => Parsed::Run(Verb::Open(OpenArgs {
                    page,
                    project_id: None,
                    session_id: None,
                    no_browser: false,
                    json: false,
                })),
                None => Parsed::Usage(
                    "usage: /open <page> (console, dashboard, usage, billing)".to_string(),
                ),
            }
        }
        "setup" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Setup(SetupArgs {
                skip: flags
                    .get("skip")
                    .map(|value| value.split(',').map(str::to_string).collect())
                    .unwrap_or_default(),
                yes: flags.contains_key("yes"),
                json: flags.contains_key("json"),
                wizard: false,
                dry_run: false,
                web: false,
            }))
        }
        "demo" => Parsed::Run(Verb::Demo),
        "status" => Parsed::Run(Verb::Session(SessionArgs {
            action: SessionCommand::Status(StatusArgs {
                name: None,
                json: false,
            }),
        })),
        // A registered head with no inline arm above: build the verb
        // through the clap tree `mn` itself parses, so tranche verbs run
        // in the session through the ordinary `Parsed::Run` door (and its
        // consent intercepts in `tui::submit`). Only a line clap cannot
        // build — bare where an argument is required, or mistyped flags —
        // resolves to `TerminalVerb`, the honest pointer to a terminal.
        // `/session` stays unknown: it is excluded from the head set
        // because `/sessions` is the one surface for conversations.
        other if is_registered_verb_head(other) => {
            let remainder = line[1 + other.len()..].trim();
            match cli_fallback_verb(other, &args, remainder) {
                Some(verb) => Parsed::Run(verb),
                None => Parsed::TerminalVerb(other.to_string()),
            }
        }
        other => Parsed::Unknown(if suggest {
            unknown_command(other)
        } else {
            format!("unknown command /{other}")
        }),
    }
}

/// `/ask <prompt>` — one shot, printed in the transcript.
fn parse_ask(args: &[String]) -> Parsed {
    let (flags, positionals) = split_flags(args);
    let prompt = flags.get("prompt").cloned();
    if prompt.is_none() && positionals.iter().all(|word| word.trim().is_empty()) {
        return Parsed::Usage("usage: /ask <prompt>".to_string());
    }
    Parsed::Run(Verb::Ask(AskArgs {
        words: positionals,
        prompt,
        output_format: flags
            .get("output-format")
            .cloned()
            .unwrap_or_else(|| "text".to_string()),
    }))
}

/// `/auth` and its subcommands.
fn parse_auth(args: &[String]) -> Parsed {
    let Some(action) = args.first() else {
        return Parsed::Usage("usage: /auth <login|logout|status|whoami>".to_string());
    };
    match action.as_str() {
        "login" => {
            let (flags, _) = split_flags(&args[1..]);
            Parsed::Run(Verb::Auth(AuthArgs {
                action: AuthCommand::Login(AuthLoginArgs {
                    no_browser: flags.contains_key("no-browser"),
                    with_token: flags.get("with-token").cloned(),
                    client_name: flags.get("client-name").cloned(),
                    tier: flags.get("tier").cloned(),
                }),
            }))
        }
        "logout" => Parsed::Run(Verb::Auth(AuthArgs {
            action: AuthCommand::Logout(AuthLogoutArgs {}),
        })),
        "status" => Parsed::Run(Verb::Auth(AuthArgs {
            action: AuthCommand::Status(AuthStatusArgs {}),
        })),
        "whoami" => Parsed::Run(Verb::Auth(AuthArgs {
            action: AuthCommand::Whoami(WhoamiArgs {}),
        })),
        other => Parsed::Unknown(format!(
            "unknown auth command {other:?} — use login, logout, status or whoami"
        )),
    }
}

/// `/config` and its subcommands. Bare `/config` opens the editor.
fn parse_config(args: &[String]) -> Parsed {
    let Some(action) = args.first() else {
        return Parsed::Run(Verb::Config(ConfigArgs {
            action: ConfigCommand::Edit(ConfigEditArgs { json: false }),
        }));
    };
    match action.as_str() {
        "get" => match args.get(1) {
            Some(key) => Parsed::Run(Verb::Config(ConfigArgs {
                action: ConfigCommand::Get(ConfigGetArgs {
                    key: key.clone(),
                    json: false,
                }),
            })),
            None => Parsed::Usage("usage: /config get <key>".to_string()),
        },
        "set" => match (args.get(1), args.get(2)) {
            (Some(key), Some(value)) => Parsed::Run(Verb::Config(ConfigArgs {
                action: ConfigCommand::Set(ConfigSetArgs {
                    key: key.clone(),
                    value: value.clone(),
                    json: false,
                }),
            })),
            _ => Parsed::Usage("usage: /config set <key> <value>".to_string()),
        },
        "list" => Parsed::Run(Verb::Config(ConfigArgs {
            action: ConfigCommand::List(ConfigListArgs { json: false }),
        })),
        "explain" => match args.get(1) {
            Some(key) => Parsed::Run(Verb::Config(ConfigArgs {
                action: ConfigCommand::Explain(ConfigExplainArgs {
                    key: key.clone(),
                    json: false,
                }),
            })),
            None => Parsed::Usage("usage: /config explain <key>".to_string()),
        },
        "edit" => Parsed::Run(Verb::Config(ConfigArgs {
            action: ConfigCommand::Edit(ConfigEditArgs { json: false }),
        })),
        other => Parsed::Unknown(format!(
            "unknown config command {other:?} — use get, set, list, explain or edit"
        )),
    }
}

/// `/cloud` and its subcommands: the profile this session reads.
fn parse_cloud(args: &[String]) -> Parsed {
    match args.first().map(String::as_str) {
        Some("login") => Parsed::Run(Verb::Auth(AuthArgs {
            action: AuthCommand::Login(AuthLoginArgs {
                no_browser: false,
                with_token: None,
                client_name: None,
                tier: None,
            }),
        })),
        Some("logout") => Parsed::Run(Verb::Auth(AuthArgs {
            action: AuthCommand::Logout(AuthLogoutArgs {}),
        })),
        Some("status") => Parsed::Run(Verb::Auth(AuthArgs {
            action: AuthCommand::Status(AuthStatusArgs {}),
        })),
        Some("whoami") => Parsed::Run(Verb::Auth(AuthArgs {
            action: AuthCommand::Whoami(WhoamiArgs {}),
        })),
        Some("sync") => {
            let (flags, _) = split_flags(&args[1..]);
            Parsed::Run(Verb::Cloud(CloudArgs {
                action: CloudCommand::Sync(SyncArgs {
                    dry_run: flags.contains_key("dry-run"),
                    watch: false,
                    json: flags.contains_key("json"),
                }),
            }))
        }
        Some("credits") => Parsed::Run(Verb::Cloud(CloudArgs {
            action: CloudCommand::Credits(CreditsArgs { json: false }),
        })),
        Some("billing") => {
            Parsed::Usage("usage: /cloud billing — see /billing <invoices|plan|limits>".to_string())
        }
        Some("profile") => match args.get(1).map(String::as_str) {
            Some("set") => match (args.get(2), args.get(3)) {
                (Some(key), Some(value)) => Parsed::Run(Verb::Cloud(CloudArgs {
                    action: CloudCommand::Profile(ProfileArgs {
                        action: ProfileCommand::Set(ProfileSetArgs {
                            key: key.clone(),
                            value: value.clone(),
                            json: false,
                        }),
                    }),
                })),
                _ => Parsed::Usage("usage: /cloud profile set <key> <value>".to_string()),
            },
            _ => Parsed::Run(Verb::Cloud(CloudArgs {
                action: CloudCommand::Profile(ProfileArgs {
                    action: ProfileCommand::Show(ProfileShowArgs { json: false }),
                }),
            })),
        },
        Some(_) => Parsed::Usage("usage: /cloud <login|logout|status|whoami|profile>".to_string()),
        None => Parsed::Usage("usage: /cloud <login|logout|status|whoami|profile>".to_string()),
    }
}

/// `/billing` and its subcommands.
fn parse_billing(args: &[String]) -> Parsed {
    match args.first().map(String::as_str) {
        Some("invoices") => Parsed::Run(Verb::Billing(BillingCommands {
            action: BillingCommand::Invoices(BillingInvoicesArgs { json: false }),
        })),
        Some("plan") => Parsed::Run(Verb::Billing(BillingCommands {
            action: BillingCommand::Plan(BillingPlanArgs { json: false }),
        })),
        Some("limits") => Parsed::Run(Verb::Billing(BillingCommands {
            action: BillingCommand::Limits(BillingLimitsArgs { json: false }),
        })),
        Some("credits") => Parsed::Run(Verb::Cloud(CloudArgs {
            action: CloudCommand::Credits(CreditsArgs { json: false }),
        })),
        _ => Parsed::Usage("usage: /billing <invoices|plan|limits>".to_string()),
    }
}

/// `/privacy` and its subcommands.
fn parse_privacy(args: &[String]) -> Parsed {
    match args.first().map(String::as_str) {
        Some("status") => Parsed::Run(Verb::Privacy(PrivacyArgs {
            action: PrivacyCommand::Status(PrivacyStatusArgs { json: false }),
        })),
        Some("on") => Parsed::Run(Verb::Privacy(PrivacyArgs {
            action: PrivacyCommand::On(PrivacyOnArgs { json: false }),
        })),
        Some("off") => Parsed::Run(Verb::Privacy(PrivacyArgs {
            action: PrivacyCommand::Off(PrivacyOffArgs { json: false }),
        })),
        Some("mode") => match args.get(1) {
            Some(mode) => Parsed::Run(Verb::Privacy(PrivacyArgs {
                action: PrivacyCommand::Mode(PrivacyModeArgs {
                    mode: mode.clone(),
                    json: false,
                }),
            })),
            None => Parsed::Usage("usage: /privacy mode <mode>".to_string()),
        },
        Some("show-data") => Parsed::Run(Verb::Privacy(PrivacyArgs {
            action: PrivacyCommand::ShowData(PrivacyShowDataArgs { json: false }),
        })),
        _ => Parsed::Usage("usage: /privacy <status|on|off|mode|show-data>".to_string()),
    }
}

/// `/telemetry` and its subcommands.
fn parse_telemetry(args: &[String]) -> Parsed {
    match args.first().map(String::as_str) {
        Some("status") => Parsed::Run(Verb::Telemetry(TelemetryArgs {
            action: TelemetryCommand::Status(TelemetryStatusArgs { json: false }),
        })),
        Some("on") => Parsed::Run(Verb::Telemetry(TelemetryArgs {
            action: TelemetryCommand::On(TelemetryOnArgs { json: false }),
        })),
        Some("off") => Parsed::Run(Verb::Telemetry(TelemetryArgs {
            action: TelemetryCommand::Off(TelemetryOffArgs { json: false }),
        })),
        _ => Parsed::Usage("usage: /telemetry <status|on|off>".to_string()),
    }
}

/// `/audit` and its subcommands. Bare `/audit` is the status surface; the
/// subcommands keep answering as verbs in the transcript.
fn parse_audit(args: &[String]) -> Parsed {
    match args.first().map(String::as_str) {
        None => Parsed::AuditOverlay,
        Some("show") => Parsed::Run(Verb::Audit(AuditArgs {
            action: AuditCommand::Show(AuditShowArgs {
                limit: 50,
                json: false,
            }),
        })),
        Some("verify") => Parsed::Run(Verb::Audit(AuditArgs {
            action: AuditCommand::Verify(AuditVerifyArgs { json: false }),
        })),
        Some("export") => Parsed::Run(Verb::Audit(AuditArgs {
            action: AuditCommand::Export(AuditExportArgs {
                out: None,
                json: false,
            }),
        })),
        _ => Parsed::Usage("usage: /audit <show|verify|export>".to_string()),
    }
}

/// `/receipt` and its subcommands.
fn parse_receipt(args: &[String]) -> Parsed {
    match args.first().map(String::as_str) {
        Some("write") => Parsed::Run(Verb::Receipt(ReceiptArgs {
            action: ReceiptCommand::Write(ReceiptWriteArgs {
                commit: None,
                json: false,
            }),
        })),
        Some("show") => Parsed::Run(Verb::Receipt(ReceiptArgs {
            action: ReceiptCommand::Show(ReceiptShowArgs {
                commit: None,
                json: false,
            }),
        })),
        Some("verify") => Parsed::Run(Verb::Receipt(ReceiptArgs {
            action: ReceiptCommand::Verify(ReceiptVerifyArgs {
                commit: None,
                json: false,
            }),
        })),
        _ => Parsed::Usage("usage: /receipt <write|show|verify>".to_string()),
    }
}

/// `/agents` and its subcommands.
fn parse_agents(args: &[String]) -> Parsed {
    match args.first().map(String::as_str) {
        Some("run") => match args.get(1).cloned() {
            Some(task) => Parsed::Run(Verb::Agents(AgentsArgs {
                action: AgentsCommand::Run(AgentRunArgs { task, json: false }),
            })),
            None => Parsed::Usage("usage: /agents run <task>".to_string()),
        },
        Some("list") => Parsed::Run(Verb::Agents(AgentsArgs {
            action: AgentsCommand::List(AgentListArgs { json: false }),
        })),
        Some("result") => match args.get(1) {
            Some(id) => Parsed::Run(Verb::Agents(AgentsArgs {
                action: AgentsCommand::Result(AgentResultArgs {
                    id: id.clone(),
                    json: false,
                }),
            })),
            None => Parsed::Usage("usage: /agents result <id>".to_string()),
        },
        Some("unpack") => match args.get(1) {
            Some(id) => Parsed::Run(Verb::Agents(AgentsArgs {
                action: AgentsCommand::Unpack(AgentUnpackArgs {
                    id: id.clone(),
                    json: false,
                }),
            })),
            None => Parsed::Usage("usage: /agents unpack <id>".to_string()),
        },
        _ => Parsed::Usage("usage: /agents <run|list|result|unpack>".to_string()),
    }
}

/// `/completion` and its subcommands.
fn parse_completion(args: &[String]) -> Parsed {
    match args.first().map(String::as_str) {
        Some("show") => match args.get(1) {
            Some(shell) => Parsed::Run(Verb::Completion(CompletionArgs {
                action: CompletionCommand::Show(CompletionShowArgs {
                    shell: shell.clone(),
                    output: None,
                    check: false,
                    json: false,
                }),
            })),
            None => Parsed::Usage("usage: /completion show <shell>".to_string()),
        },
        Some("install") => match args.get(1) {
            Some(shell) => Parsed::Run(Verb::Completion(CompletionArgs {
                action: CompletionCommand::Install(CompletionInstallArgs {
                    shell: Some(shell.clone()),
                    json: false,
                }),
            })),
            None => Parsed::Usage("usage: /completion install <shell>".to_string()),
        },
        Some("uninstall") => match args.get(1) {
            Some(shell) => Parsed::Run(Verb::Completion(CompletionArgs {
                action: CompletionCommand::Uninstall(CompletionUninstallArgs {
                    shell: Some(shell.clone()),
                }),
            })),
            None => Parsed::Usage("usage: /completion uninstall <shell>".to_string()),
        },
        _ => Parsed::Usage("usage: /completion <show|install|uninstall> <shell>".to_string()),
    }
}

/// `/bench` and its subcommands.
fn parse_bench(args: &[String]) -> Parsed {
    use crate::bench::{AblationArgs, BenchArgs, BenchCommand, RunArgs, ScoreboardArgs, Suite};
    match args.first().map(String::as_str) {
        Some("run") => {
            let (flags, _) = split_flags(&args[1..]);
            let suite = match flags.get("suite").map(String::as_str) {
                Some("trs") => Suite::Trs,
                Some("kg") => Suite::Kg,
                _ => Suite::Mts,
            };
            Parsed::Run(Verb::Bench(BenchArgs {
                command: BenchCommand::Run(RunArgs {
                    suite,
                    dataset: None,
                    model: flags.get("model").cloned(),
                    effort: flags.get("effort").cloned(),
                    n: flags
                        .get("n")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(3),
                    seed: 20_261_110,
                    bootstrap: 10_000,
                    ci_level: 0.95,
                    output: flags.get("output").map(PathBuf::from),
                    ablation: flags.contains_key("ablation"),
                    fail_below: None,
                }),
            }))
        }
        Some("scoreboard") => {
            let (flags, positionals) = split_flags(&args[1..]);
            let input = flags
                .get("input")
                .cloned()
                .or_else(|| positionals.first().cloned());
            match input {
                Some(input) => Parsed::Run(Verb::Bench(BenchArgs {
                    command: BenchCommand::Scoreboard(ScoreboardArgs {
                        input: PathBuf::from(input),
                        regenerate: flags.contains_key("regenerate"),
                    }),
                })),
                None => Parsed::Usage("usage: /bench scoreboard --input <file>".to_string()),
            }
        }
        Some("ablation") => {
            let (flags, _) = split_flags(&args[1..]);
            Parsed::Run(Verb::Bench(BenchArgs {
                command: BenchCommand::Ablation(AblationArgs {
                    input: flags.get("input").map(PathBuf::from),
                    run_pending: flags.contains_key("run-pending"),
                }),
            }))
        }
        _ => Parsed::Usage("usage: /bench <run|scoreboard|ablation>".to_string()),
    }
}

/// `/tasks` and its subcommands.
fn parse_tasks(args: &[String]) -> Parsed {
    let Some(action) = args.first() else {
        return Parsed::Tasks(TasksCommand::Show);
    };
    match action.as_str() {
        "run" => {
            let command = args[1..].join(" ");
            if command.trim().is_empty() {
                Parsed::Usage("usage: /tasks run <command>".to_string())
            } else {
                Parsed::Tasks(TasksCommand::Run(command))
            }
        }
        "status" | "list" => Parsed::Tasks(TasksCommand::Status),
        "logs" | "log" => Parsed::Tasks(TasksCommand::Logs(args.get(1).cloned())),
        "cancel" | "stop" | "kill" => match args.get(1) {
            Some(id) => Parsed::Tasks(TasksCommand::Cancel(id.clone())),
            None => Parsed::Usage("usage: /tasks cancel <id>".to_string()),
        },
        other => Parsed::Unknown(format!(
            "unknown tasks command {other:?} — use run, status, logs, or cancel"
        )),
    }
}

/// A miss that names the command closest to what was typed.
///
/// The palette is the list of things that exist, so suggestions come from it
/// rather than from a second hand-written list that can drift.
fn unknown_command(typed: &str) -> String {
    let mut heads: Vec<String> = crate::tui::overlays::command_rows::palette_items()
        .into_iter()
        .filter_map(|item| item.command.strip_prefix('/').map(str::to_string))
        .filter_map(|command| command.split_whitespace().next().map(str::to_string))
        .collect();
    heads.sort();
    heads.dedup();

    let closest = heads
        .into_iter()
        .map(|head| {
            let distance = edit_distance(typed, &head);
            (distance, head)
        })
        .filter(|(distance, _)| *distance <= 2)
        .min();

    match closest {
        Some((_, head)) => format!("unknown command /{typed} — did you mean /{head}? type /help"),
        None => format!("unknown command /{typed} — type /help or press ctrl-k for the palette"),
    }
}

/// Levenshtein distance, capped at the caller's threshold by simple DP.
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0; b.len() + 1];
    for (i, left) in a.iter().enumerate() {
        current[0] = i + 1;
        for (j, right) in b.iter().enumerate() {
            let cost = usize::from(left != right);
            current[j + 1] = (previous[j] + cost)
                .min(previous[j + 1] + 1)
                .min(current[j] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b.len()]
}

fn parse_skill(args: &[String]) -> Parsed {
    let Some(action) = args.first() else {
        return Parsed::Usage(SKILL_USAGE.to_string());
    };
    let rest = &args[1..];
    match action.as_str() {
        "add" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage("usage: /skill add <path> [--name <name>]".to_string());
            }
            let path = positional[0].clone();
            let name = flags.get("name").cloned();
            Parsed::Run(Verb::Skills(SkillArgs {
                action: SkillCommand::Add(SkillAddArgs { path, name }),
            }))
        }
        "list" => {
            let (flags, _positional) = split_flags(rest);
            let detail = flags.contains_key("detail") || flags.contains_key("d");
            let tag = flags.get("tag").cloned();
            let json = flags.contains_key("json");
            Parsed::Run(Verb::Skills(SkillArgs {
                action: SkillCommand::List(SkillListArgs { detail, tag, json }),
            }))
        }
        "remove" | "rm" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage(
                    "usage: /skill remove <name> [--force] [--yes] [--dry-run]".to_string(),
                );
            }
            let name = positional[0].clone();
            let force = flags.contains_key("force") || flags.contains_key("f");
            let yes = flags.contains_key("yes");
            let dry_run = flags.contains_key("dry-run");
            Parsed::Run(Verb::Skills(SkillArgs {
                action: SkillCommand::Remove(SkillRemoveArgs {
                    name,
                    yes,
                    dry_run,
                    force,
                }),
            }))
        }
        "run" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage("usage: /skill run <name> [KEY=VALUE...]".to_string());
            }
            let name = positional[0].clone();
            let skill_args = positional[1..].to_vec();
            let json = flags.contains_key("json");
            Parsed::Run(Verb::Skills(SkillArgs {
                action: SkillCommand::Run(SkillRunArgs {
                    name,
                    args: skill_args,
                    json,
                }),
            }))
        }
        "edit" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage("usage: /skill edit <name> [--editor <editor>]".to_string());
            }
            let name = positional[0].clone();
            let editor = flags
                .get("editor")
                .cloned()
                .or_else(|| flags.get("e").cloned());
            Parsed::Run(Verb::Skills(SkillArgs {
                action: SkillCommand::Edit(SkillEditArgs { name, editor }),
            }))
        }
        other => Parsed::Unknown(format!("unknown skill command {other:?}\n{SKILL_USAGE}")),
    }
}

/// `/import <source> <action>` — the external import verb from inside the
/// session. Options before the action sit at the source level, options after
/// it at the action level; the nearer level wins when the verb resolves them,
/// exactly as it does on the command line.
const IMPORT_USAGE: &str = "usage: /import <source> <probe|dry-run|apply> [--from-file FILE] \
     [--api-base URL] [--external-namespace NAME]";

fn parse_import(args: &[String]) -> Parsed {
    let Some(source) = args.first().map(String::as_str) else {
        return Parsed::Usage(IMPORT_USAGE.to_string());
    };
    if source != "supermemory" {
        return Parsed::Unknown(format!("unknown import source {source:?}\n{IMPORT_USAGE}"));
    }

    let mut source_options = ExternalImportOptions::default();
    let mut action_options = ExternalImportOptions::default();
    let mut action_word: Option<&str> = None;
    let mut words = args[1..].iter();
    while let Some(word) = words.next() {
        if let Some(rest) = word.strip_prefix("--") {
            let (key, inline) = match rest.split_once('=') {
                Some((key, value)) => (key, Some(value.to_string())),
                None => (rest, None),
            };
            let value = inline.or_else(|| {
                if words
                    .clone()
                    .next()
                    .is_some_and(|next| !next.starts_with("--"))
                {
                    words.next().cloned()
                } else {
                    None
                }
            });
            let options = if action_word.is_some() {
                &mut action_options
            } else {
                &mut source_options
            };
            match key {
                "from-file" | "from" => options.from_file = value.map(PathBuf::from),
                "api-base" => options.api_base = value,
                "external-namespace" => options.external_namespace = value,
                _ => {
                    return Parsed::Unknown(format!(
                        "unknown import option --{key}\n{IMPORT_USAGE}"
                    ));
                }
            }
        } else if action_word.is_none() && matches!(word.as_str(), "probe" | "dry-run" | "apply") {
            action_word = Some(word);
        } else {
            return Parsed::Unknown(format!("unknown import argument {word:?}\n{IMPORT_USAGE}"));
        }
    }

    let action = match action_word {
        Some("probe") => Some(ExternalImportAction::Probe(action_options)),
        Some("apply") => Some(ExternalImportAction::Apply(action_options)),
        Some(_) => Some(ExternalImportAction::DryRun(action_options)),
        None => None,
    };
    Parsed::Run(Verb::Import(ImportArgs {
        source: Some(ImportSourceCommand::External(ExternalImportArgs {
            shared: source_options,
            action,
        })),
        shared: ExternalImportOptions::default(),
    }))
}

fn parse_vault(args: &[String]) -> Parsed {
    // No argument opens the surface. A usage dump under a key that is supposed
    // to be a place to look at beliefs is what made the vault feel like a
    // database; `/vault help` still prints the verbs for anyone who wants them.
    let Some(action) = args.first() else {
        return Parsed::VaultOpen { subject: None };
    };
    let rest = &args[1..];
    match action.as_str() {
        "help" => Parsed::Usage(VAULT_USAGE.to_string()),
        "init" => Parsed::Run(Verb::Vault(VaultArgs {
            action: VaultCommand::Init,
        })),
        "status" => Parsed::Run(Verb::Vault(VaultArgs {
            action: VaultCommand::Status,
        })),
        "sync" => {
            let (flags, _) = split_flags(rest);
            let project = flags.get("project").cloned();
            let team = flags.get("team").cloned();
            if project.is_some() && team.is_some() {
                return Parsed::Unknown(
                    "--project and --team cannot be combined; choose one scope".to_string(),
                );
            }
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Sync { project, team },
            }))
        }
        "asof" => {
            let (flags, positional) = split_flags(rest);
            let at = flags
                .get("at")
                .cloned()
                .or_else(|| positional.first().cloned());
            let knew = flags.get("knew").cloned();
            let name = flags.get("name").cloned();
            let limit = flags
                .get("limit")
                .and_then(|value| value.parse().ok())
                .unwrap_or(200);
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::AsOf {
                    at,
                    knew,
                    name,
                    limit,
                },
            }))
        }
        "history" => match rest.first() {
            Some(name) => Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::History { name: name.clone() },
            })),
            None => Parsed::Usage("usage: /vault history <name>".to_string()),
        },
        "contradictions" => {
            let (flags, positional) = split_flags(rest);
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Contradictions {
                    name: flags
                        .get("name")
                        .cloned()
                        .or_else(|| positional.first().cloned()),
                },
            }))
        }
        "remember" => parse_remember(rest),
        "forget" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage(
                    "usage: /vault forget <name> [--reason ...] [--apply]".to_string(),
                );
            }
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Forget {
                    name: positional[0].clone(),
                    reason: flags
                        .get("reason")
                        .cloned()
                        .unwrap_or_else(|| "forgotten from session".to_string()),
                    apply: flags.contains_key("apply"),
                },
            }))
        }
        "correct" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage(
                    "usage: /vault correct <name> [--summary ...] [--reason ...]".to_string(),
                );
            }
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Correct {
                    name: positional[0].clone(),
                    new_name: flags.get("new-name").cloned(),
                    summary: flags.get("summary").cloned(),
                    confidence: flags.get("confidence").and_then(|value| value.parse().ok()),
                    reason: flags
                        .get("reason")
                        .cloned()
                        .unwrap_or_else(|| "corrected from session".to_string()),
                },
            }))
        }
        "recall" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage("usage: /vault recall <query>".to_string());
            }
            let limit = flags
                .get("limit")
                .and_then(|value| value.parse().ok())
                .unwrap_or(10);
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Recall {
                    query: positional,
                    limit,
                    at: flags.get("at").cloned(),
                },
            }))
        }
        "link" => {
            let (flags, positional) = split_flags(rest);
            if positional.len() < 3 {
                return Parsed::Usage(
                    "usage: /vault link <source> <target> <kind> [--confidence 1.0] [--reason ...]"
                        .to_string(),
                );
            }
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Link {
                    source: positional[0].clone(),
                    target: positional[1].clone(),
                    kind: positional[2].clone(),
                    confidence: flags
                        .get("confidence")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(1.0),
                    reason: flags
                        .get("reason")
                        .cloned()
                        .unwrap_or_else(|| "linked from session".to_string()),
                },
            }))
        }
        "unlink" => {
            let (flags, positional) = split_flags(rest);
            if positional.len() < 3 {
                return Parsed::Usage(
                    "usage: /vault unlink <source> <target> <kind> [--reason ...]".to_string(),
                );
            }
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Unlink {
                    source: positional[0].clone(),
                    target: positional[1].clone(),
                    kind: positional[2].clone(),
                    reason: flags
                        .get("reason")
                        .cloned()
                        .unwrap_or_else(|| "unlinked from session".to_string()),
                },
            }))
        }
        "search" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage("usage: /vault search <query>".to_string());
            }
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Search {
                    query: positional,
                    limit: flags
                        .get("limit")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(10),
                    semantic: flags.contains_key("semantic"),
                    at: flags.get("at").cloned(),
                },
            }))
        }
        "export" => {
            let (flags, positional) = split_flags(rest);
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Export {
                    output: flags
                        .get("output")
                        .or_else(|| flags.get("o"))
                        .cloned()
                        .or_else(|| positional.first().cloned()),
                    format: flags
                        .get("format")
                        .cloned()
                        .unwrap_or_else(|| "json".to_string()),
                    include_history: flags.contains_key("include-history")
                        || flags.contains_key("history"),
                    kind: flags.get("kind").cloned(),
                },
            }))
        }
        "import" => {
            let (flags, positional) = split_flags(rest);
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Import {
                    input: flags
                        .get("input")
                        .or_else(|| flags.get("i"))
                        .cloned()
                        .or_else(|| positional.first().cloned()),
                    format: flags
                        .get("format")
                        .cloned()
                        .unwrap_or_else(|| "json".to_string()),
                    dry_run: flags.contains_key("dry-run"),
                    on_conflict: flags
                        .get("on-conflict")
                        .cloned()
                        .unwrap_or_else(|| "skip".to_string()),
                },
            }))
        }
        "gc" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Gc {
                    keep: flags
                        .get("keep")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(20),
                    apply: flags.contains_key("apply"),
                },
            }))
        }
        "prune" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Prune {
                    keep_days: flags
                        .get("keep-days")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(365),
                    apply: flags.contains_key("apply"),
                },
            }))
        }
        "reindex" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Reindex {
                    embeddings: flags.contains_key("embeddings"),
                    full: flags.contains_key("full"),
                },
            }))
        }
        "stats" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Stats {
                    json: flags.contains_key("json"),
                    growth: flags.contains_key("growth"),
                },
            }))
        }
        "backup" => {
            let (flags, positional) = split_flags(rest);
            let Some(output) = flags
                .get("output")
                .or_else(|| flags.get("o"))
                .cloned()
                .or_else(|| positional.first().cloned())
            else {
                return Parsed::Usage("usage: /vault backup <file>".to_string());
            };
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Backup {
                    output,
                    include_wal: flags.contains_key("include-wal"),
                    compress: flags.contains_key("compress"),
                },
            }))
        }
        "restore" => {
            let (flags, positional) = split_flags(rest);
            let Some(input) = flags
                .get("input")
                .or_else(|| flags.get("i"))
                .cloned()
                .or_else(|| positional.first().cloned())
            else {
                return Parsed::Usage("usage: /vault restore <file>".to_string());
            };
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Restore {
                    input,
                    verify: !flags.contains_key("no-verify"),
                    force: flags.contains_key("force"),
                },
            }))
        }
        "audit" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Audit {
                    limit: flags
                        .get("limit")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(50),
                    kind: flags.get("kind").cloned(),
                    json: flags.contains_key("json"),
                },
            }))
        }
        "merge" => {
            let (flags, positional) = split_flags(rest);
            if positional.len() < 2 {
                return Parsed::Usage(
                    "usage: /vault merge <from> <into> [--reason ...]".to_string(),
                );
            }
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Merge {
                    from: positional[0].clone(),
                    into: positional[1].clone(),
                    reason: flags
                        .get("reason")
                        .cloned()
                        .unwrap_or_else(|| "merged from session".to_string()),
                },
            }))
        }
        "duplicates" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Duplicates {
                    at: flags.get("at").cloned(),
                    json: flags.contains_key("json"),
                },
            }))
        }
        "top" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Top {
                    limit: flags
                        .get("limit")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(20),
                    kind: flags.get("kind").cloned(),
                    at: flags.get("at").cloned(),
                },
            }))
        }
        "timeline" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Timeline {
                    limit: flags
                        .get("limit")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(50),
                    at: flags.get("at").cloned(),
                    kind: flags.get("kind").cloned(),
                    include_observations: flags.contains_key("include-observations"),
                },
            }))
        }
        "explain" => match rest.first() {
            Some(name) => Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Explain {
                    name: name.clone(),
                    at: None,
                },
            })),
            None => Parsed::Usage("usage: /vault explain <name> [--at WHEN]".to_string()),
        },
        "graph" => {
            let (flags, positional) = split_flags(rest);
            let Some(name) = positional.first() else {
                return Parsed::Usage("usage: /vault graph <name> [--depth 2]".to_string());
            };
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Graph {
                    name: name.clone(),
                    depth: flags
                        .get("depth")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(2),
                    at: flags.get("at").cloned(),
                    json: flags.contains_key("json"),
                },
            }))
        }
        // A word that is not a verb is a subject: `/vault auth` asks about
        // `auth`, which is the line someone types when a claim in the
        // transcript names one.
        _ => Parsed::VaultOpen {
            subject: Some(args.join(" ")),
        },
    }
}

fn parse_remember(rest: &[String]) -> Parsed {
    let mut iter = rest.iter();
    let Some(name) = iter.next() else {
        return Parsed::Usage("usage: /vault remember <name> [--kind K] <fact…>".to_string());
    };
    if name.starts_with("--") {
        return Parsed::Usage("usage: /vault remember <name> [--kind K] <fact…>".to_string());
    }
    let mut kind = "fact".to_string();
    let mut confidence = None;
    let mut entity_kind = "concept".to_string();
    let mut text = Vec::new();
    while let Some(token) = iter.next() {
        match token.as_str() {
            "--kind" => kind = iter.next().cloned().unwrap_or_else(|| "fact".into()),
            "--confidence" => confidence = iter.next().and_then(|value| value.parse().ok()),
            "--entity-kind" => {
                entity_kind = iter.next().cloned().unwrap_or_else(|| "concept".into())
            }
            other if other.starts_with("--") => {
                let bare = &other[2..];
                if OBSERVATION_KINDS.contains(&bare) {
                    kind = bare.to_string();
                } else {
                    text.push(other.to_string());
                }
            }
            other => text.push(other.to_string()),
        }
    }
    if text.is_empty() {
        return Parsed::Usage("the fact is empty: /vault remember <name> <fact…>".to_string());
    }
    Parsed::Run(Verb::Vault(VaultArgs {
        action: VaultCommand::Remember {
            name: name.clone(),
            kind,
            confidence,
            entity_kind,
            text,
            // The TUI has no authored identity of its own; the write path
            // falls back to MEMNOTH_USER, then the OS user.
            author: None,
        },
    }))
}

fn parse_kg(args: &[String]) -> Parsed {
    let Some(action) = args.first() else {
        return Parsed::Usage(KG_USAGE.to_string());
    };
    let rest = &args[1..];
    match action.as_str() {
        "index" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Index {
                    full: flags.contains_key("full"),
                    no_embed: flags.contains_key("no-embed"),
                },
            }))
        }
        "status" => Parsed::Run(Verb::Kg(KgArgs {
            action: KgCommand::Status,
        })),
        "viz" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Viz {
                    limit: flags
                        .get("limit")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(1800),
                },
            }))
        }
        "impact" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage("usage: /kg impact <symbol>".to_string());
            }
            let depth = flags
                .get("depth")
                .and_then(|value| value.parse().ok())
                .unwrap_or(2);
            Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Impact {
                    symbol: positional.join(" "),
                    depth,
                },
            }))
        }
        "search" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage("usage: /kg search <query>".to_string());
            }
            let limit = flags
                .get("limit")
                .and_then(|value| value.parse().ok())
                .unwrap_or(20);
            Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Search {
                    query: positional,
                    limit,
                },
            }))
        }
        "explore" => match rest.first() {
            Some(symbol) => Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Explore {
                    symbol: symbol.clone(),
                },
            })),
            None => Parsed::Usage("usage: /kg explore <symbol>".to_string()),
        },
        "refs" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage("usage: /kg refs <symbol>".to_string());
            }
            Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Refs {
                    symbol: positional.join(" "),
                    limit: flags
                        .get("limit")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(100),
                },
            }))
        }
        "callers" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage("usage: /kg callers <symbol>".to_string());
            }
            Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Callers {
                    symbol: positional.join(" "),
                    limit: flags
                        .get("limit")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(50),
                },
            }))
        }
        "callees" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage("usage: /kg callees <symbol>".to_string());
            }
            Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Callees {
                    symbol: positional.join(" "),
                    limit: flags
                        .get("limit")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(50),
                },
            }))
        }
        "def" => match rest.first() {
            Some(symbol) => Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Def {
                    symbol: symbol.clone(),
                },
            })),
            None => Parsed::Usage("usage: /kg def <symbol>".to_string()),
        },
        "diff-impact" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::DiffImpact {
                    staged: flags.contains_key("staged"),
                },
            }))
        }
        "callpath" => {
            let (_, positional) = split_flags(rest);
            if positional.len() < 2 {
                return Parsed::Usage("usage: /kg callpath <from> <to>".to_string());
            }
            Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Callpath {
                    from: positional[0].clone(),
                    to: positional[1].clone(),
                },
            }))
        }
        "outline" => match rest.first() {
            Some(file) => Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Outline { file: file.clone() },
            })),
            None => Parsed::Usage("usage: /kg outline <file>".to_string()),
        },
        "tree" => match rest.first() {
            Some(dir) => Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Tree { dir: dir.clone() },
            })),
            None => Parsed::Usage("usage: /kg tree <dir>".to_string()),
        },
        "review" => {
            let (flags, _) = split_flags(rest);
            // `/kg review --base main` is the same verb the CLI has, so the
            // revision travels with it: `split_flags` keeps the value after the
            // flag, and `review` itself refuses `--staged --base` together.
            // A bare `--base` is asked for, not guessed: reviewing the working
            // tree because the revision was missing is the wrong answer.
            let base = flags.get("base").cloned();
            if base.as_deref() == Some("true") {
                return Parsed::Usage("usage: /kg review [--staged | --base <rev>]".to_string());
            }
            Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Review {
                    staged: flags.contains_key("staged"),
                    base,
                },
            }))
        }
        "semdiff" => {
            let (_, positional) = split_flags(rest);
            if positional.len() < 2 {
                return Parsed::Usage("usage: /kg semdiff <base> <head>".to_string());
            }
            Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Semdiff {
                    base: positional[0].clone(),
                    head: positional[1].clone(),
                },
            }))
        }
        "tests-for" => match rest.first() {
            Some(symbol) => Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::TestsFor {
                    symbol: symbol.clone(),
                },
            })),
            None => Parsed::Usage("usage: /kg tests-for <symbol>".to_string()),
        },
        "owners" => match rest.first() {
            Some(path) => Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Owners { path: path.clone() },
            })),
            None => Parsed::Usage("usage: /kg owners <path>".to_string()),
        },
        "dead-code" => Parsed::Run(Verb::Kg(KgArgs {
            action: KgCommand::DeadCode,
        })),
        "cycles" => Parsed::Run(Verb::Kg(KgArgs {
            action: KgCommand::Cycles,
        })),
        "hotspots" => Parsed::Run(Verb::Kg(KgArgs {
            action: KgCommand::Hotspots,
        })),
        "unused-exports" => Parsed::Run(Verb::Kg(KgArgs {
            action: KgCommand::UnusedExports,
        })),
        "deps" => match rest.first() {
            Some(file) => Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Deps { file: file.clone() },
            })),
            None => Parsed::Usage("usage: /kg deps <file>".to_string()),
        },
        "query" => {
            let (_, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage("usage: /kg query <expr>".to_string());
            }
            Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Query {
                    expr: positional.join(" "),
                },
            }))
        }
        "watch" => Parsed::Run(Verb::Kg(KgArgs {
            action: KgCommand::Watch,
        })),
        "serve" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Serve {
                    port: flags
                        .get("port")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(3030),
                },
            }))
        }
        other => Parsed::Unknown(format!("unknown kg command {other:?}\n{KG_USAGE}")),
    }
}

fn parse_worktree(args: &[String]) -> Parsed {
    let Some(action) = args.first() else {
        return Parsed::Usage("usage: /worktree create|list|clean|diff ...".to_string());
    };
    let rest = &args[1..];
    match action.as_str() {
        "create" => {
            let (flags, positional) = split_flags(rest);
            let Some(name) = positional.first() else {
                return Parsed::Usage(
                    "usage: /worktree create <name> [--branch B] [--base B]".to_string(),
                );
            };
            Parsed::Run(Verb::Worktree(WorktreeArgs {
                action: WorktreeCommand::Create(WorktreeCreateArgs {
                    name: name.clone(),
                    branch: flags.get("branch").cloned(),
                    base: flags.get("base").cloned(),
                    json: flags.contains_key("json"),
                }),
            }))
        }
        "list" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Worktree(WorktreeArgs {
                action: WorktreeCommand::List(WorktreeListArgs {
                    json: flags.contains_key("json"),
                }),
            }))
        }
        "clean" => {
            let (flags, positional) = split_flags(rest);
            let Some(name) = positional.first() else {
                return Parsed::Usage(
                    "usage: /worktree clean <name> [--force] [--yes] [--dry-run]".to_string(),
                );
            };
            Parsed::Run(Verb::Worktree(WorktreeArgs {
                action: WorktreeCommand::Clean(WorktreeCleanArgs {
                    name: name.clone(),
                    yes: flags.contains_key("yes"),
                    dry_run: flags.contains_key("dry-run"),
                    force: flags.contains_key("force"),
                    json: flags.contains_key("json"),
                }),
            }))
        }
        "diff" => {
            let (flags, positional) = split_flags(rest);
            let Some(from) = positional.first() else {
                return Parsed::Usage("usage: /worktree diff <from> [to] [paths...]".to_string());
            };
            Parsed::Run(Verb::Worktree(WorktreeArgs {
                action: WorktreeCommand::Diff(WorktreeDiffArgs {
                    from: from.clone(),
                    to: positional.get(1).cloned(),
                    paths: positional.iter().skip(2).cloned().collect(),
                    json: flags.contains_key("json"),
                }),
            }))
        }
        other => Parsed::Usage(format!(
            "unknown worktree command {other:?}\nusage: /worktree create|list|clean|diff"
        )),
    }
}

fn parse_batch(args: &[String]) -> Parsed {
    let (flags, positional) = split_flags(args);
    if positional.is_empty() {
        return Parsed::Usage(
            "usage: /batch <task> [--workers N] [--command \"cmd args\"]".to_string(),
        );
    }
    Parsed::Run(Verb::Batch(BatchCmdArgs {
        task: positional.join(" "),
        workers: flags
            .get("workers")
            .and_then(|value| value.parse().ok())
            .unwrap_or(4),
        command: flags
            .get("command")
            .map(|value| value.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default(),
        claim_glob: flags.get("claim-glob").cloned(),
        claim_ttl: flags
            .get("claim-ttl")
            .and_then(|value| value.parse().ok())
            .unwrap_or(1800),
        workdir: flags.get("workdir").cloned(),
        format: flags
            .get("format")
            .cloned()
            .unwrap_or_else(|| "text".to_string()),
        json: flags.contains_key("json"),
    }))
}

fn parse_parallel(args: &[String]) -> Parsed {
    let (flags, positional) = split_flags(args);
    let Some(command) = positional.first() else {
        return Parsed::Usage(
            "usage: /parallel <command> [targets...] [--max-concurrent N]".to_string(),
        );
    };
    Parsed::Run(Verb::Parallel(ParallelArgs {
        command: command.clone(),
        targets: positional.iter().skip(1).cloned().collect(),
        args: flags
            .get("args")
            .map(|value| value.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default(),
        max_concurrent: flags
            .get("max-concurrent")
            .and_then(|value| value.parse().ok())
            .unwrap_or(4),
        json: flags.contains_key("json"),
    }))
}

fn parse_automation(args: &[String]) -> Parsed {
    let Some(group) = args.first() else {
        return Parsed::Usage("usage: /automation hooks|action|ci ...".to_string());
    };
    let rest = &args[1..];
    match group.as_str() {
        "hooks" => {
            if rest.first().map(String::as_str) != Some("install") {
                return Parsed::Usage("usage: /automation hooks install [--force]".to_string());
            }
            let (flags, _) = split_flags(&rest[1..]);
            Parsed::Run(Verb::Automation(AutomationArgs {
                action: AutomationCommand::Hook(HookArgs {
                    action: HookCommand::Install(HookInstallArgs {
                        force: flags.contains_key("force"),
                        json: flags.contains_key("json"),
                    }),
                }),
            }))
        }
        "action" => {
            if rest.first().map(String::as_str) != Some("init") {
                return Parsed::Usage("usage: /automation action init [--name N]".to_string());
            }
            let (flags, _) = split_flags(&rest[1..]);
            Parsed::Run(Verb::Automation(AutomationArgs {
                action: AutomationCommand::Action(ActionArgs {
                    action: ActionCommand::Init(ActionInitArgs {
                        name: flags.get("name").cloned(),
                        kg_index: !flags.contains_key("no-kg-index"),
                        sync: !flags.contains_key("no-sync"),
                        force: flags.contains_key("force"),
                        json: flags.contains_key("json"),
                    }),
                }),
            }))
        }
        "ci" => match rest.first().map(String::as_str) {
            Some("detect") => {
                let (flags, _) = split_flags(&rest[1..]);
                Parsed::Run(Verb::Automation(AutomationArgs {
                    action: AutomationCommand::Ci(CiArgs {
                        action: CiCommand::Detect(CiDetectArgs {
                            json: flags.contains_key("json"),
                        }),
                    }),
                }))
            }
            Some("index") => {
                let (flags, _) = split_flags(&rest[1..]);
                Parsed::Run(Verb::Automation(AutomationArgs {
                    action: AutomationCommand::Ci(CiArgs {
                        action: CiCommand::Index(CiIndexArgs {
                            full: flags.contains_key("full"),
                            no_embed: flags.contains_key("no-embed"),
                            sync: flags.contains_key("sync"),
                            force: flags.contains_key("force"),
                            json: flags.contains_key("json"),
                        }),
                    }),
                }))
            }
            _ => Parsed::Usage("usage: /automation ci detect|index".to_string()),
        },
        other => Parsed::Usage(format!(
            "unknown automation group {other:?}\nusage: /automation hooks|action|ci"
        )),
    }
}

fn parse_docs(args: &[String]) -> Parsed {
    let (flags, _) = split_flags(args);
    Parsed::Run(Verb::Docs(DocsArgs {
        output: flags
            .get("output")
            .or_else(|| flags.get("o"))
            .map(PathBuf::from),
        man: flags.contains_key("man"),
        check: flags.contains_key("check"),
    }))
}

fn parse_serve(args: &[String]) -> Parsed {
    let (flags, _) = split_flags(args);
    Parsed::Run(Verb::Serve(ServeArgs {
        port: flags
            .get("port")
            .and_then(|value| value.parse().ok())
            .unwrap_or(3030),
        host: flags
            .get("host")
            .cloned()
            .unwrap_or_else(|| "127.0.0.1".to_string()),
        cors: flags.contains_key("cors"),
        token: flags.get("token").cloned(),
        graph_path: flags.get("graph-path").cloned(),
        json: flags.contains_key("json"),
    }))
}

fn parse_watch(args: &[String]) -> Parsed {
    let (flags, _) = split_flags(args);
    Parsed::Run(Verb::Watch(WatchArgs {
        port: flags.get("port").and_then(|value| value.parse().ok()),
        debounce: flags
            .get("debounce")
            .and_then(|value| value.parse().ok())
            .unwrap_or(500),
        vault_changes: flags.contains_key("vault-changes"),
        once: flags.contains_key("once"),
        json: flags.contains_key("json"),
    }))
}

fn parse_mcp(args: &[String]) -> Parsed {
    match args.first().map(String::as_str) {
        Some("doctor") => Parsed::Run(Verb::Mcp(McpArgs {
            action: McpCommand::Doctor,
        })),
        // Minting prints a bearer into the transcript, and the transcript is
        // a durable record: the token would outlive its own expiry in the
        // session log. Terminal-only by default (D26).
        Some("token") => Parsed::Info(
            "`mcp token` mints a bearer and prints it — run it in a terminal:\n  memnoth mcp token [--project ID] [--team ID]"
                .to_string(),
        ),
        Some("refresh") => {
            let (flags, _) = split_flags(&args[1..]);
            Parsed::Run(Verb::Mcp(McpArgs {
                action: McpCommand::Refresh {
                    clients: flags
                        .get("clients")
                        .map(|value| {
                            value
                                .split(',')
                                .map(str::trim)
                                .filter(|client| !client.is_empty())
                                .map(ToString::to_string)
                                .collect()
                        })
                        .unwrap_or_default(),
                    project: flags.get("project").cloned(),
                    team: flags.get("team").cloned(),
                },
            }))
        }
        Some("list") => Parsed::Run(Verb::Mcp(McpArgs {
            action: McpCommand::List,
        })),
        Some("activity") => Parsed::Run(Verb::Mcp(McpArgs {
            action: McpCommand::Activity {
                json: args[1..].iter().any(|arg| arg == "--json"),
            },
        })),
        Some("test") => {
            let (flags, _) = split_flags(&args[1..]);
            Parsed::Run(Verb::Mcp(McpArgs {
                action: McpCommand::Test {
                    tool: flags.get("tool").cloned(),
                    profile: flags.get("profile").cloned(),
                    clients: flags
                        .get("clients")
                        .map(|value| {
                            value
                                .split(',')
                                .map(str::trim)
                                .filter(|client| !client.is_empty())
                                .map(ToString::to_string)
                                .collect()
                        })
                        .unwrap_or_default(),
                    allow_writes: args[1..].iter().any(|arg| arg == "--allow-writes"),
                    upload: args[1..].iter().any(|arg| arg == "--upload"),
                },
            }))
        }
        Some("add" | "call" | "serve" | "selftest") => Parsed::Info(
            "`mcp serve`, `mcp add`, `mcp call` and `mcp selftest` need the real terminal or a \
             stdio pipe; run them from a shell:\n  memnoth mcp serve"
                .to_string(),
        ),
        _ => Parsed::Usage("usage: /mcp <doctor|token|refresh|list|activity|test>".to_string()),
    }
}

/// The project verbs, as `/projects --help` would write them.
const PROJECTS_USAGE: &str = "usage: /projects <list | create <name> [--visibility org|restricted] | rename <id> <name> | \
     delete <id> --yes | use <id> | use --clear | unassigned | file <session> [--project ID] | \
     access <list <id> | grant <id> --user ID|--team ID --level LEVEL | revoke <id> --user ID|--team ID> | \
     set-visibility <id> org|restricted>";
const PROJECTS_ACCESS_USAGE: &str = "usage: /projects access <list <id> | grant <id> --user ID|--team ID \
     --level viewer|developer|admin | revoke <id> --user ID|--team ID>";

/// `/projects` — the org's projects, from inside the session.
fn parse_projects(args: &[String]) -> Parsed {
    let Some(action) = args.first() else {
        return Parsed::Run(Verb::Projects(ProjectsArgs {
            action: ProjectsCommand::List(ProjectsListArgs { json: false }),
        }));
    };
    let rest = &args[1..];
    match action.as_str() {
        "list" => Parsed::Run(Verb::Projects(ProjectsArgs {
            action: ProjectsCommand::List(ProjectsListArgs { json: false }),
        })),
        "create" => {
            let (flags, positional) = split_flags(rest);
            match joined_words(&positional) {
                Some(name) => Parsed::Run(Verb::Projects(ProjectsArgs {
                    action: ProjectsCommand::Create(ProjectsCreateArgs {
                        name,
                        visibility: flags.get("visibility").cloned(),
                        json: false,
                    }),
                })),
                None => Parsed::Usage(PROJECTS_USAGE.to_string()),
            }
        }
        "rename" => {
            let (_, positional) = split_flags(rest);
            match (
                positional.first(),
                joined_words(positional.get(1..).unwrap_or(&[])),
            ) {
                (Some(id), Some(name)) => Parsed::Run(Verb::Projects(ProjectsArgs {
                    action: ProjectsCommand::Rename(ProjectsRenameArgs {
                        id: id.clone(),
                        name,
                        json: false,
                    }),
                })),
                _ => Parsed::Usage(PROJECTS_USAGE.to_string()),
            }
        }
        "delete" => {
            let (flags, positional) = split_flags(rest);
            let Some(id) = positional.first() else {
                return Parsed::Usage(PROJECTS_USAGE.to_string());
            };
            if !flags.contains_key("yes") {
                // Deleting asks a yes/no question on stdin, and the session already
                // owns the terminal: the prompt would be unanswerable, or worse,
                // answered by whatever key was pressed next. Here the answer is a
                // flag the person types on purpose.
                return Parsed::Usage(
                    "deleting a project asks for confirmation, and this session owns the \
                     terminal — answer it by typing the flag:\n  /projects delete <id> --yes"
                        .to_string(),
                );
            }
            Parsed::Run(Verb::Projects(ProjectsArgs {
                action: ProjectsCommand::Delete(ProjectsDeleteArgs {
                    id: id.clone(),
                    yes: true,
                    dry_run: false,
                    json: false,
                }),
            }))
        }
        // A bare `use` prints the current choice; `--clear` stops filing. The
        // id is checked against the org's list by the verb itself, so a typo is
        // answered with the projects that exist rather than stored.
        "use" => {
            let (flags, positional) = split_flags(rest);
            Parsed::Run(Verb::Projects(ProjectsArgs {
                action: ProjectsCommand::Use(ProjectsUseArgs {
                    id: positional.first().cloned(),
                    clear: flags.contains_key("clear"),
                    json: false,
                }),
            }))
        }
        // The queue the console calls "awaiting a project", and the verb that
        // empties it. Both live here because a person filing a session is in the
        // session, not on the console.
        "unassigned" => Parsed::Run(Verb::Projects(ProjectsArgs {
            action: ProjectsCommand::Unassigned(ProjectsUnassignedArgs { json: false }),
        })),
        "file" => {
            let (flags, positional) = split_flags(rest);
            match positional.first() {
                Some(session) => Parsed::Run(Verb::Projects(ProjectsArgs {
                    action: ProjectsCommand::File(ProjectsFileArgs {
                        session: session.clone(),
                        project: flags.get("project").cloned(),
                        json: false,
                    }),
                })),
                None => Parsed::Usage(PROJECTS_USAGE.to_string()),
            }
        }
        "access" => {
            let (sub, sub_rest) = match rest.split_first() {
                Some((first, tail)) => (first.as_str(), tail),
                None => return Parsed::Usage(PROJECTS_ACCESS_USAGE.to_string()),
            };
            let (flags, positional) = split_flags(sub_rest);
            let id = positional.first().cloned();
            match (sub, id) {
                ("list", Some(id)) => Parsed::Run(Verb::Projects(ProjectsArgs {
                    action: ProjectsCommand::Access(ProjectsAccessArgs {
                        action: ProjectsAccessCommand::List(ProjectsAccessListArgs {
                            id,
                            json: false,
                        }),
                    }),
                })),
                ("grant", Some(id)) => {
                    let level = flags.get("level").cloned();
                    match level {
                        Some(level) => Parsed::Run(Verb::Projects(ProjectsArgs {
                            action: ProjectsCommand::Access(ProjectsAccessArgs {
                                action: ProjectsAccessCommand::Grant(ProjectsAccessGrantArgs {
                                    id,
                                    user: flags.get("user").cloned(),
                                    team: flags.get("team").cloned(),
                                    level,
                                    json: false,
                                }),
                            }),
                        })),
                        None => Parsed::Usage(PROJECTS_ACCESS_USAGE.to_string()),
                    }
                }
                ("revoke", Some(id)) => Parsed::Run(Verb::Projects(ProjectsArgs {
                    action: ProjectsCommand::Access(ProjectsAccessArgs {
                        action: ProjectsAccessCommand::Revoke(ProjectsAccessRevokeArgs {
                            id,
                            user: flags.get("user").cloned(),
                            team: flags.get("team").cloned(),
                            json: false,
                        }),
                    }),
                })),
                _ => Parsed::Usage(PROJECTS_ACCESS_USAGE.to_string()),
            }
        }
        "set-visibility" => {
            let (_, positional) = split_flags(rest);
            match (positional.first(), positional.get(1)) {
                (Some(id), Some(visibility)) => Parsed::Run(Verb::Projects(ProjectsArgs {
                    action: ProjectsCommand::SetVisibility(ProjectsSetVisibilityArgs {
                        id: id.clone(),
                        visibility: visibility.clone(),
                        json: false,
                    }),
                })),
                _ => Parsed::Usage(PROJECTS_USAGE.to_string()),
            }
        }
        other => Parsed::Unknown(format!(
            "unknown projects command {other:?}\n{PROJECTS_USAGE}"
        )),
    }
}

/// The key verbs, as `/keys --help` would write them.
const KEYS_USAGE: &str = "usage: /keys <list | create [--name N] [--scope read|write|admin] \
                       [--project ID] [--expires-in-days N | --never-expires] | revoke <id> | revoke-all --yes>";

/// `/keys` — the org's API keys, from inside the session.
///
/// Minting is refused here rather than run: a new key prints its secret once, and
/// the session writes every answer into its transcript on disk, so the one and
/// only copy of that credential would be persisted in a session file.
fn parse_keys(args: &[String]) -> Parsed {
    let Some(action) = args.first() else {
        return Parsed::Run(Verb::Keys(KeysArgs {
            action: KeysCommand::List(KeysListArgs { json: false }),
        }));
    };
    let rest = &args[1..];
    match action.as_str() {
        "list" => Parsed::Run(Verb::Keys(KeysArgs {
            action: KeysCommand::List(KeysListArgs { json: false }),
        })),
        "create" => {
            // A form, not a transcript answer: the secret is shown once and a
            // session writes every answer to a file on disk. Whatever was typed
            // becomes the form's starting values, so no flag is dropped.
            let (flags, _) = split_flags(rest);
            let never_expires = flags.contains_key("never-expires");
            if never_expires && flags.contains_key("expires-in-days") {
                return Parsed::Unknown(
                    "--expires-in-days and --never-expires cannot be combined".to_string(),
                );
            }
            let expires_in_days = match flags.get("expires-in-days") {
                Some(raw) => match raw.parse::<i64>() {
                    Ok(days) if days > 0 => Some(days),
                    _ => {
                        return Parsed::Unknown(
                            "--expires-in-days takes a positive number of days".to_string(),
                        );
                    }
                },
                None => None,
            };
            Parsed::KeyCreate {
                name: flags.get("name").cloned(),
                scope: flags.get("scope").cloned(),
                project: flags.get("project").cloned(),
                expires_in_days,
                never_expires,
            }
        }
        "revoke" => match rest.first() {
            Some(id) => {
                let (flags, _) = split_flags(rest);
                Parsed::Run(Verb::Keys(KeysArgs {
                    action: KeysCommand::Revoke(KeysRevokeArgs {
                        id: id.clone(),
                        yes: flags.contains_key("yes"),
                        dry_run: flags.contains_key("dry-run"),
                        json: false,
                    }),
                }))
            }
            None => Parsed::Usage(KEYS_USAGE.to_string()),
        },
        "revoke-all" => {
            let (flags, _) = split_flags(rest);
            if !flags.contains_key("yes") {
                return Parsed::Usage(
                    "revoking every key asks for confirmation, and this session owns the \
                     terminal — answer it by typing the flag:\n  /keys revoke-all --yes"
                        .to_string(),
                );
            }
            Parsed::Run(Verb::Keys(KeysArgs {
                action: KeysCommand::RevokeAll(KeysRevokeAllArgs {
                    yes: true,
                    dry_run: false,
                    json: false,
                }),
            }))
        }
        other => Parsed::Unknown(format!("unknown keys command {other:?}\n{KEYS_USAGE}")),
    }
}

/// The org verbs, as `/org --help` would write them.
const ORG_USAGE: &str = "usage: /org <show | rename <name> | members | add-member <email> \
                       [--role owner|admin|member] | set-role <user-id> <role> | \
                       remove-member <user-id> | invites | invite [<email>] [--role ROLE] | \
                       withdraw <id> | sso | seats | ip-clause | dpa-clause | \
                       extension-install <spec> | extension-uninstall <name> | \
                       audit [--limit N] [--action ACTION] | orgs | switch-org <slug> | \
                       namespace [show | set <name>]>";
// The /org page lists the same verbs as controls; adding one without a row
// fails the directory-actions coverage test.

/// `/org` — the tenant, its roster and its invites, from inside the session.
///
/// `invite` is refused like `/keys create`: the response carries the invite's link
/// and code exactly once, and this session persists every answer to disk.
fn parse_org(args: &[String]) -> Parsed {
    let Some(action) = args.first() else {
        return Parsed::OrganizationOverlay;
    };
    let rest = &args[1..];
    match action.as_str() {
        "show" => Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::Show(OrgShowArgs { json: false }),
        })),
        "rename" => {
            let (_, positional) = split_flags(rest);
            match joined_words(&positional) {
                Some(name) => Parsed::Run(Verb::Org(OrgArgs {
                    action: OrgCommand::Rename(OrgRenameArgs { name, json: false }),
                })),
                None => Parsed::Usage(ORG_USAGE.to_string()),
            }
        }
        "members" => Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::Members(OrgMembersArgs { json: false }),
        })),
        "add-member" => {
            let (flags, positional) = split_flags(rest);
            match positional.first() {
                Some(email) => Parsed::Run(Verb::Org(OrgArgs {
                    action: OrgCommand::AddMember(OrgAddMemberArgs {
                        email: email.clone(),
                        role: flags.get("role").cloned(),
                        json: false,
                    }),
                })),
                None => Parsed::Usage(ORG_USAGE.to_string()),
            }
        }
        "set-role" => {
            let (_, positional) = split_flags(rest);
            match (positional.first(), positional.get(1)) {
                (Some(user_id), Some(role)) => Parsed::Run(Verb::Org(OrgArgs {
                    action: OrgCommand::SetRole(OrgSetRoleArgs {
                        user_id: user_id.clone(),
                        role: role.clone(),
                        json: false,
                    }),
                })),
                _ => Parsed::Usage(ORG_USAGE.to_string()),
            }
        }
        "remove-member" => match rest.first() {
            Some(user_id) => Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::RemoveMember(OrgRemoveMemberArgs {
                    user_id: user_id.clone(),
                    json: false,
                }),
            })),
            None => Parsed::Usage(ORG_USAGE.to_string()),
        },
        "invites" => Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::Invites(OrgInvitesArgs { json: false }),
        })),
        "invite" => {
            // Same reason as `/keys create`: the link and the code exist in the
            // response and never again, and this session persists its answers.
            let (flags, positional) = split_flags(rest);
            Parsed::Invite {
                email: positional.first().cloned(),
                role: flags.get("role").cloned(),
            }
        }
        "withdraw" => match rest.first() {
            Some(id) => Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::Withdraw(OrgWithdrawArgs {
                    id: id.clone(),
                    json: false,
                }),
            })),
            None => Parsed::Usage(ORG_USAGE.to_string()),
        },
        // The read-only and configuration verbs. They were reachable from the
        // CLI but not from the session, which made the docs describe operations
        // the overlay could not run.
        "sso" => Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::Sso(OrgSsoArgs { json: false }),
        })),
        "seats" => Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::Seats,
        })),
        "ip-clause" => Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::IpClause(OrgIpClauseArgs { json: false }),
        })),
        "dpa-clause" => Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::DpaClause(OrgDpaClauseArgs { json: false }),
        })),
        "extension-install" => match rest.first() {
            Some(spec) => Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::ExtensionInstall(OrgExtensionInstallArgs {
                    spec: spec.clone(),
                }),
            })),
            None => Parsed::Usage("usage: /org extension-install <spec>".to_string()),
        },
        "extension-uninstall" => match rest.first() {
            Some(name) => Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::ExtensionUninstall(OrgExtensionUninstallArgs {
                    name: name.clone(),
                }),
            })),
            None => Parsed::Usage("usage: /org extension-uninstall <name>".to_string()),
        },
        "namespace" => {
            let (_, positional) = split_flags(rest);
            match positional.first().map(String::as_str) {
                None | Some("show") => Parsed::Run(Verb::Org(OrgArgs {
                    action: OrgCommand::Namespace(OrgNamespaceArgs {
                        action: OrgNamespaceAction::Show,
                    }),
                })),
                Some("set") => match positional.get(1) {
                    Some(name) => Parsed::Run(Verb::Org(OrgArgs {
                        action: OrgCommand::Namespace(OrgNamespaceArgs {
                            action: OrgNamespaceAction::Set { name: name.clone() },
                        }),
                    })),
                    None => Parsed::Usage("usage: /org namespace set <name>".to_string()),
                },
                Some(_) => Parsed::Usage("usage: /org namespace <show | set <name>>".to_string()),
            }
        }
        "audit" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::Audit(OrgAuditArgs {
                    limit: flags
                        .get("limit")
                        .and_then(|value| value.parse::<i64>().ok()),
                    action: flags.get("action").cloned(),
                    json: false,
                }),
            }))
        }
        "orgs" => Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::Orgs(OrgOrgsArgs { json: false }),
        })),
        "switch-org" => match rest.first() {
            Some(slug) => Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::SwitchOrg(OrgSwitchArgs {
                    slug: slug.clone(),
                    json: false,
                }),
            })),
            None => Parsed::Usage("usage: /org switch-org <slug>".to_string()),
        },
        other => Parsed::Unknown(format!("unknown org command {other:?}\n{ORG_USAGE}")),
    }
}

/// The team verbs, including the invite that joins an organization.
const TEAMS_USAGE: &str = "usage: /teams <list | create <name> | members [<id>] | join <code> | \
     claim <task> | release <task> | tasks [--pending] [--in-progress] [--done] | \
     inbox [--broadcast] [--ack] | presence [--stale] [--sync] | lock <path> [--ttl N] | \
     handoff <task> <target> [message] | review <task> <reviewer> [message] | \
     audit [--range 7d] [--session ID] | namespace [name] | provenance [--limit N] | \
     disputed | enforce | import-export --from-claude <path> | --export <path>>";

/// `/team` — local-only team surface (namespaces, review inbox, attribution,
/// availability). No account, no org, no remote claim.
fn parse_local_team(args: &[String]) -> Parsed {
    use crate::cli::{TeamArgs, TeamLocalCommand};
    let action = match args.first().map(String::as_str) {
        Some("namespace") => TeamLocalCommand::Namespace,
        Some("inbox") => TeamLocalCommand::Inbox,
        Some("attribution") => TeamLocalCommand::Attribution,
        Some("memory") => TeamLocalCommand::Memory,
        _ => return Parsed::Usage("usage: /team namespace|inbox|attribution|memory".to_string()),
    };
    Parsed::Run(Verb::Team(TeamArgs {
        action: Some(action),
    }))
}

/// `/teams` — the org's teams, and the invite that joins one.
fn parse_teams(args: &[String]) -> Parsed {
    let list = || {
        Parsed::Run(Verb::Teams(TeamsArgs {
            action: TeamsCommand::List(TeamsListArgs { json: false }),
        }))
    };
    let Some(action) = args.first() else {
        return list();
    };
    let rest = &args[1..];
    match action.as_str() {
        "list" => list(),
        "create" => match joined_words(rest) {
            Some(name) => Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Create(TeamsCreateArgs { name, json: false }),
            })),
            None => Parsed::Usage(TEAMS_USAGE.to_string()),
        },
        "members" => match rest.first() {
            Some(id) => Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Members(TeamsMembersArgs {
                    id: id.clone(),
                    json: false,
                }),
            })),
            // No id: ask with the org's teams rather than making the reader go
            // and copy a uuid out of `/teams`.
            None => Parsed::TeamsOverlay,
        },
        "rename" => {
            let (_, positional) = split_flags(rest);
            match (
                positional.first(),
                joined_words(positional.get(1..).unwrap_or(&[])),
            ) {
                (Some(id), Some(name)) => Parsed::Run(Verb::Teams(TeamsArgs {
                    action: TeamsCommand::Rename(TeamsRenameArgs {
                        id: id.clone(),
                        name,
                        json: false,
                    }),
                })),
                _ => Parsed::Usage("usage: /teams rename <id> <name>".to_string()),
            }
        }
        "delete" => {
            let (flags, positional) = split_flags(rest);
            match positional.first() {
                Some(id)
                    if flags.contains_key("yes")
                        || flags.contains_key("dry_run")
                        || flags.contains_key("dry-run") =>
                {
                    Parsed::Run(Verb::Teams(TeamsArgs {
                        action: TeamsCommand::Delete(TeamsDeleteArgs {
                            id: id.clone(),
                            yes: flags.contains_key("yes"),
                            dry_run: flags.contains_key("dry_run") || flags.contains_key("dry-run"),
                            json: false,
                        }),
                    }))
                }
                Some(_) => Parsed::Usage(
                    "deleting a team asks for confirmation, and this session owns the \
                     terminal — answer it by typing the flag:\n  /teams delete <id> --yes"
                        .to_string(),
                ),
                None => Parsed::Usage("usage: /teams delete <id> --yes".to_string()),
            }
        }
        "add-member" => {
            let (_, positional) = split_flags(rest);
            match (positional.first(), positional.get(1)) {
                (Some(id), Some(email)) => Parsed::Run(Verb::Teams(TeamsArgs {
                    action: TeamsCommand::AddMember(TeamsAddMemberArgs {
                        id: id.clone(),
                        email: email.clone(),
                        json: false,
                    }),
                })),
                _ => Parsed::Usage("usage: /teams add-member <id> <email>".to_string()),
            }
        }
        "remove-member" => {
            let (_, positional) = split_flags(rest);
            match (positional.first(), positional.get(1)) {
                (Some(id), Some(user_id)) => Parsed::Run(Verb::Teams(TeamsArgs {
                    action: TeamsCommand::RemoveMember(TeamsRemoveMemberArgs {
                        id: id.clone(),
                        user_id: user_id.clone(),
                        json: false,
                    }),
                })),
                _ => Parsed::Usage("usage: /teams remove-member <id> <user-id>".to_string()),
            }
        }
        "join" => match rest.first() {
            Some(code) => Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Join(TeamsJoinArgs { code: code.clone() }),
            })),
            None => Parsed::Usage(TEAMS_USAGE.to_string()),
        },
        "claim" => match rest.first() {
            Some(task_id) => Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Claim(TeamClaimArgs {
                    task_id: task_id.clone(),
                }),
            })),
            None => Parsed::Usage("usage: /teams claim <task-id>".to_string()),
        },
        "release" => match rest.first() {
            Some(task_id) => Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Release(TeamReleaseArgs {
                    task_id: task_id.clone(),
                }),
            })),
            None => Parsed::Usage("usage: /teams release <task-id>".to_string()),
        },
        "tasks" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Tasks(TeamTasksArgs {
                    pending: flags.contains_key("pending"),
                    in_progress: flags.contains_key("in-progress"),
                    done: flags.contains_key("done"),
                    json: flags.contains_key("json"),
                }),
            }))
        }
        "inbox" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Inbox(TeamInboxArgs {
                    broadcast: flags.contains_key("broadcast"),
                    ack: flags.contains_key("ack"),
                    json: flags.contains_key("json"),
                }),
            }))
        }
        "presence" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Presence(TeamPresenceArgs {
                    stale: flags.contains_key("stale"),
                    sync: flags.contains_key("sync"),
                    json: flags.contains_key("json"),
                }),
            }))
        }
        "lock" => match rest.first() {
            Some(path) => {
                let (flags, _) = split_flags(rest);
                Parsed::Run(Verb::Teams(TeamsArgs {
                    action: TeamsCommand::Lock(TeamLockArgs {
                        path: path.clone(),
                        ttl: flags
                            .get("ttl")
                            .and_then(|value| value.parse().ok())
                            .unwrap_or(3600),
                        json: flags.contains_key("json"),
                    }),
                }))
            }
            None => Parsed::Usage("usage: /teams lock <path>".to_string()),
        },
        "handoff" => match (rest.first(), rest.get(1)) {
            (Some(task_id), Some(target)) => Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Handoff(TeamHandoffArgs {
                    task_id: task_id.clone(),
                    target: target.clone(),
                    message: rest.get(2).cloned(),
                    json: false,
                }),
            })),
            _ => Parsed::Usage("usage: /teams handoff <task-id> <target>".to_string()),
        },
        "review" => match (rest.first(), rest.get(1)) {
            (Some(task_id), Some(reviewer)) => Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Review(TeamReviewArgs {
                    task_id: task_id.clone(),
                    reviewer: reviewer.clone(),
                    message: rest.get(2).cloned(),
                    json: false,
                }),
            })),
            _ => Parsed::Usage("usage: /teams review <task-id> <reviewer>".to_string()),
        },
        "audit" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Audit(TeamAuditArgs {
                    range: flags
                        .get("range")
                        .cloned()
                        .unwrap_or_else(|| "7d".to_string()),
                    session: flags.get("session").cloned(),
                    json: flags.contains_key("json"),
                }),
            }))
        }
        "namespace" => Parsed::Run(Verb::Teams(TeamsArgs {
            action: TeamsCommand::Namespace(TeamsNamespaceArgs {
                action: rest.first().cloned(),
            }),
        })),
        "provenance" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Provenance(TeamsProvenanceArgs {
                    limit: flags.get("limit").and_then(|value| value.parse().ok()),
                }),
            }))
        }
        "disputed" => Parsed::Run(Verb::Teams(TeamsArgs {
            action: TeamsCommand::Disputed(TeamsDisputedArgs {}),
        })),
        "enforce" => Parsed::Run(Verb::Teams(TeamsArgs {
            action: TeamsCommand::Enforce(TeamsEnforceArgs {}),
        })),
        "import-export" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::ImportExport(TeamsImportExportArgs {
                    from_claude: flags.get("from-claude").cloned(),
                    from_codex: flags.get("from-codex").cloned(),
                    from_omp: flags.get("from-omp").cloned(),
                    export: flags.get("export").cloned(),
                    format: flags
                        .get("format")
                        .cloned()
                        .unwrap_or_else(|| "markdown".to_string()),
                }),
            }))
        }
        other => Parsed::Unknown(format!("unknown teams command {other:?}\n{TEAMS_USAGE}")),
    }
}

/// Split `--flag value` / `--flag=value` from positional arguments.
fn split_flags(args: &[String]) -> (BTreeMap<String, String>, Vec<String>) {
    let mut flags = BTreeMap::new();
    let mut positional = Vec::new();
    let mut iter = args.iter();
    while let Some(token) = iter.next() {
        if let Some(rest) = token.strip_prefix("--") {
            if let Some((key, value)) = rest.split_once('=') {
                flags.insert(key.to_string(), value.to_string());
            } else if let Some(next) = iter.clone().next().filter(|next| !next.starts_with("--")) {
                flags.insert(rest.to_string(), next.as_str().to_string());
                iter.next();
            } else {
                flags.insert(rest.to_string(), "true".to_string());
            }
        } else {
            positional.push(token.clone());
        }
    }
    (flags, positional)
}

/// Join every remaining word with one space. Slash commands are split on
/// whitespace, but a project or team name is not one word; keeping only the
/// first token silently created a project called `My`.
fn joined_words(words: &[String]) -> Option<String> {
    let joined = words.join(" ").trim().to_string();
    (!joined.is_empty()).then_some(joined)
}

/// Character indices of `query` as a case-insensitive subsequence of `text`.
///
/// The digits name positions in the string the picker draws, so the matched
/// letters can be accented without re-colouring the whole token.
fn fuzzy_hits(query: &str, text: &str) -> Option<Vec<usize>> {
    let needle: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return Some(Vec::new());
    }
    let mut next = 0usize;
    let mut hits = Vec::new();
    for (index, ch) in text.chars().enumerate() {
        if next < needle.len() && ch.to_lowercase().next() == Some(needle[next]) {
            hits.push(index);
            next += 1;
        }
    }
    (next == needle.len()).then_some(hits)
}

/// A bounded, stable sample of real workspace files for a bare `@`.
///
/// There is no time-stamped "recent" list in the prompt state, so calling these
/// files recent would be a lie. The first files in tree order are nearby and
/// deterministic; the query narrows them with the same fuzzy matcher as ever.
/// The walk behind both mention pickers. One directory listing per
/// keystroke is the budget; a walk that collects the whole tree (build
/// output included) per keystroke is the lag this picker used to ship.
fn mention_walk(workspace_root: &Path) -> impl Iterator<Item = walkdir::Result<walkdir::DirEntry>> {
    WalkDir::new(workspace_root)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0
                || !(entry.file_type().is_dir()
                    && matches!(
                        entry.file_name().to_str(),
                        Some("target" | ".git" | "node_modules" | "dist" | "build" | ".memnoth")
                    ))
        })
}

fn nearby_files(workspace_root: &Path, limit: usize) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in mention_walk(workspace_root).filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        if let Ok(relative) = entry.path().strip_prefix(workspace_root) {
            files.push(relative.to_path_buf());
        }
        if files.len() >= limit {
            break;
        }
    }
    files.sort();
    files
}

/// Files in the workspace for a picker: a bounded tree sample when the query is
/// empty, fuzzy path matches when it is not. Relative to `workspace_root`, the
/// same rows the `@` file picker draws.
pub(crate) fn workspace_files(workspace_root: &Path, query: &str, limit: usize) -> Vec<PathBuf> {
    if query.trim().is_empty() {
        nearby_files(workspace_root, limit)
    } else {
        let mut matches = fuzzy_find_paths(workspace_root, query);
        matches.truncate(limit);
        matches
    }
}

/// Build all three groups of the unified picker from their real sources.
///
/// Skills come from the skill registry and agent roles from the compiled-in
/// agent specs plus the live child roster. Nothing here invents a name: an
/// empty group earns a plain-language placeholder row that cannot be inserted.
fn build_mention_rows(app: &App, workspace_root: &Path, query: &str) -> Vec<MentionRow> {
    const SKILL_PREFIX: &str = "@skill:";
    const AGENT_PREFIX: &str = "@agent:";
    // Match on `/` paths on every platform: Windows renders the same relative
    // path with `\`, and a person typing `@src/` should still find it.
    let match_query = query.replace('\\', "/");
    let path_like = match_query.contains('/');
    let offset = |prefix: &str| prefix.chars().count();

    let skill_names = memnoth_skills::commands::skill_names();
    let mut skills: Vec<MentionRow> = skill_names
        .iter()
        .filter_map(|name| {
            let hits = fuzzy_hits(&match_query, name)?;
            Some(MentionRow::new(
                MentionKind::Skill,
                format!("{SKILL_PREFIX}{name}"),
                String::new(),
                hits.into_iter()
                    .map(|index| index + offset(SKILL_PREFIX))
                    .collect(),
            ))
        })
        .collect();
    if skills.is_empty() {
        let why = if skill_names.is_empty() {
            "no skills installed"
        } else {
            "no matching skill"
        };
        skills.push(MentionRow::empty(MentionKind::Skill, why));
    }

    let mut agents: Vec<MentionRow> = memnoth_agent::builtin::builtin_specs()
        .into_iter()
        .filter_map(|spec| {
            let hits = fuzzy_hits(&match_query, &spec.name)?;
            Some(MentionRow::new(
                MentionKind::Agent,
                format!("{AGENT_PREFIX}{}", spec.name),
                spec.description,
                hits.into_iter()
                    .map(|index| index + offset(AGENT_PREFIX))
                    .collect(),
            ))
        })
        .collect();
    for child in crate::tui::agents::roster(app) {
        let Some(hits) = fuzzy_hits(&match_query, &child.role) else {
            continue;
        };
        let name = format!("{AGENT_PREFIX}{}", child.role);
        if agents.iter().any(|row| row.name == name) {
            continue;
        }
        agents.push(MentionRow::new(
            MentionKind::Agent,
            name,
            format!("child run {}", child.agent_id),
            hits.into_iter()
                .map(|index| index + offset(AGENT_PREFIX))
                .collect(),
        ));
    }
    if agents.is_empty() {
        agents.push(MentionRow::empty(MentionKind::Agent, "no matching agent"));
    }

    let paths = if query.is_empty() {
        nearby_files(workspace_root, 8)
    } else {
        fuzzy_find_paths(workspace_root, query)
    };
    let mut files: Vec<MentionRow> = paths
        .into_iter()
        .filter_map(|path| {
            let plain = path.to_string_lossy().to_string();
            let hits = fuzzy_hits(&match_query, &plain.replace('\\', "/"))?;
            Some(MentionRow::new(
                MentionKind::File,
                format!("@{plain}"),
                String::new(),
                hits.into_iter().map(|index| index + 1).collect(),
            ))
        })
        .collect();
    if files.is_empty() {
        let why = if query.is_empty() {
            "no files in workspace"
        } else {
            "no matching file"
        };
        files.push(MentionRow::empty(MentionKind::File, why));
    }

    // A path-like query is a request for a file: put that group first. For a
    // bare `@` the category order is the one the footer names — skills,
    // agents, files — so every group is visible without scrolling.
    if path_like {
        files.into_iter().chain(skills).chain(agents).collect()
    } else {
        skills.into_iter().chain(agents).chain(files).collect()
    }
}

/// Fuzzy find paths relative to workspace root.
///
/// Matches files whose path contains all query characters in order (subsequence match).
/// Returns paths relative to workspace_root, sorted by match quality (shorter paths first,
/// then by path).
fn fuzzy_find_paths(workspace_root: &Path, query: &str) -> Vec<PathBuf> {
    if query.is_empty() {
        return Vec::new();
    }

    // Paths are compared with `/` on every platform. On Windows the same
    // relative path renders with `\`, which made `@src/` find nothing.
    let query_lower = query.replace('\\', "/").to_lowercase();
    let mut matches = Vec::new();

    // Walk the workspace directory once, streaming: collecting every file
    // first (the old shape) materialised the whole tree per keystroke.
    // Examination and match caps bound the worst case on huge roots; the
    // heavy directories are pruned by `mention_walk`.
    let mut examined = 0usize;
    for entry in mention_walk(workspace_root)
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
    {
        examined += 1;
        if examined > 8192 || matches.len() >= 200 {
            break;
        }
        let path = entry.path();
        if let Ok(rel_path) = path.strip_prefix(workspace_root) {
            let path_str = rel_path.to_string_lossy().replace('\\', "/").to_lowercase();
            if is_subsequence(&query_lower, &path_str) {
                matches.push(rel_path.to_path_buf());
            }
        }
    }

    // Sort by: match score (exact prefix > shorter path > alphabetical)
    matches.sort_by(|a, b| {
        let a_str = a.to_string_lossy().to_lowercase();
        let b_str = b.to_string_lossy().to_lowercase();

        // Prefer exact prefix matches
        let a_prefix = a_str.starts_with(&query_lower);
        let b_prefix = b_str.starts_with(&query_lower);
        match (a_prefix, b_prefix) {
            (true, false) => return std::cmp::Ordering::Less,
            (false, true) => return std::cmp::Ordering::Greater,
            _ => {}
        }

        // Then by path length (shorter first)
        let a_len = a_str.len();
        let b_len = b_str.len();
        if a_len != b_len {
            return a_len.cmp(&b_len);
        }

        // Then alphabetically
        a_str.cmp(&b_str)
    });

    // Limit to reasonable number for UI
    matches.truncate(50);
    matches
}

/// Check if `needle` is a subsequence of `haystack` (case-insensitive, already lowered).
fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut needle_chars = needle.chars().peekable();
    for ch in haystack.chars() {
        if needle_chars.peek() == Some(&ch) {
            needle_chars.next();
            if needle_chars.peek().is_none() {
                return true;
            }
        }
    }
    false
}

const VAULT_USAGE: &str = "usage: /vault init|status|sync [--project ID | --team ID]|asof|history|contradictions|remember|recall|forget|correct|link|unlink|search|export|import|gc|prune|reindex|stats|backup|restore|audit|merge|duplicates|top|timeline|explain|graph";
const SKILL_USAGE: &str = "usage: /skill add|list|remove|run|edit";
const KG_USAGE: &str = "usage: /kg index|status|viz|impact|search|explore|refs|callers|callees|def|diff-impact|semdiff|callpath|outline|tree|review|tests-for|owners|dead-code|cycles|hotspots|unused-exports|deps|query|watch|serve";

/// Plain text search results as one answer, with the empty case said plainly.
///
/// Both halves are reported even when one fails: a missing vault must not hide
/// what the graph found, and vice versa.
pub fn combined_search_answer(
    vault: &Result<Value, String>,
    graph: &Result<Value, String>,
) -> String {
    let mut parts = Vec::new();
    let mut counts = Vec::new();

    match vault {
        Ok(data) => {
            let count = data["count"].as_u64().unwrap_or(0) as usize;
            counts.push(count);
            if count == 0 {
                parts.push("vault: nothing matches".to_string());
            } else {
                parts.push(render_recall_hits(data));
            }
        }
        Err(error) => parts.push(format!("vault: unavailable ({error})")),
    }

    match graph {
        Ok(data) => {
            let count = data["count"].as_u64().unwrap_or(0) as usize;
            counts.push(count);
            if count == 0 {
                parts.push("graph: no symbol matches".to_string());
            } else {
                parts.push(render_symbol_hits(data));
            }
        }
        Err(error) => parts.push(format!("graph: unavailable ({error})")),
    }

    if counts.len() == 2 && counts.iter().all(|count| *count == 0) {
        return "Nothing in the vault or the code graph matches that.\n\
                Build the graph with `memnoth kg index`, or record what you know with\n\
                `memnoth vault remember <name> <fact…>`."
            .to_string();
    }

    parts.join("\n\n")
}

/// Render the vault's `recall` JSON as a short list.
///
/// Read from the JSON rather than from a `kg`/`vault` type on purpose: the TUI
/// only needs names and scores, and the JSON shape is the documented contract
/// (`--json` promises the same fields).
fn render_recall_hits(data: &Value) -> String {
    let mut out = String::from("vault\n");
    for hit in data["hits"].as_array().into_iter().flatten() {
        out.push_str(&format!(
            "  {:<28} {:<9} {:.2}  {}\n",
            hit["name"].as_str().unwrap_or("?"),
            hit["kind"].as_str().unwrap_or("?"),
            hit["score"].as_f64().unwrap_or(0.0),
            hit["summary"].as_str().unwrap_or("")
        ));
    }
    out.trim_end().to_string()
}

/// Render the graph's `search` JSON as a short list.
fn render_symbol_hits(data: &Value) -> String {
    let mut out = String::from("graph\n");
    for hit in data["hits"].as_array().into_iter().flatten() {
        let container = hit["container"].as_str().filter(|value| !value.is_empty());
        let qualified = match container {
            Some(container) => format!("{container}::{}", hit["name"].as_str().unwrap_or("?")),
            None => hit["name"].as_str().unwrap_or("?").to_string(),
        };
        out.push_str(&format!(
            "  {:<40} {:<10} {}:{}\n",
            qualified,
            hit["kind"].as_str().unwrap_or("?"),
            hit["path"].as_str().unwrap_or("?"),
            hit["line"].as_u64().unwrap_or(0)
        ));
    }
    out.trim_end().to_string()
}

/// A path, shortened for a header line (`~` for the home directory).
///
/// No verbatim prefix ever reaches the screen: canonicalized Windows paths
/// arrive as `\\?\E:\…` (or `\\?\UNC\server\share`), and showing that raw
/// is noise the person cannot act on. UNC paths render in their ordinary
/// `\\server\share` form; local paths lose the prefix entirely.
pub fn display_path(path: &std::path::Path) -> String {
    let raw = path.display().to_string();
    let text = raw
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .or_else(|| raw.strip_prefix(r"\\?\").map(str::to_string))
        .unwrap_or(raw);
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    if let Some(home) = home {
        let home = home.display().to_string();
        if !home.is_empty() && text.starts_with(&home) {
            return format!("~{}", &text[home.len()..]);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_path_never_shows_the_verbatim_prefix() {
        assert_eq!(
            display_path(std::path::Path::new(r"\\?\E:\memnoth-prod\CLI\temp")),
            r"E:\memnoth-prod\CLI\temp"
        );
        assert_eq!(
            display_path(std::path::Path::new(r"\\?\UNC\server\share\repo")),
            r"\\server\share\repo"
        );
        assert_eq!(
            display_path(std::path::Path::new(r"E:\plain\path")),
            r"E:\plain\path"
        );
    }

    #[test]
    fn followups_are_derived_from_real_tool_and_write_facts() {
        let facts = TurnFacts {
            tools: vec![("cargo test".into(), true), ("read file".into(), false)],
            writes: vec!["/ws/src/main.rs".into()],
        };
        let items = derive_followups(&facts);
        assert!(!items.is_empty());
        assert!(items.len() <= 4);
        assert!(
            items
                .iter()
                .any(|item| item.label.contains("rerun cargo test")),
            "a failed test is re-offered: {items:?}"
        );
        assert!(
            items.iter().any(|item| item.label.contains("main.rs")),
            "the written path is named: {items:?}"
        );
        for item in &items {
            assert!(item.label.chars().count() <= 160);
            assert!(item.prompt.len() <= 160);
        }
    }

    #[test]
    fn no_followups_without_a_substantive_successful_turn() {
        // An empty answer, an error and a turn with no facts all show nothing.
        assert!(derive_followups(&TurnFacts::default()).is_empty());
        let mut app = App::new("s", false);
        app.push(EntryRole::Error, "the turn failed");
        app.set_follow_ups(None, derive_followups(&TurnFacts::default()));
        assert!(app.follow_ups.is_empty());
        app.set_follow_ups(Some(0), Vec::new());
        assert!(app.follow_ups.is_empty());
    }

    #[test]
    fn a_passing_test_is_never_reoffered() {
        let facts = TurnFacts {
            tools: vec![("cargo test".into(), false)],
            writes: Vec::new(),
        };
        let labels: Vec<String> = derive_followups(&facts)
            .into_iter()
            .map(|item| item.label)
            .collect();
        assert!(
            !labels.iter().any(|label| label.contains("rerun")),
            "re-running a suite that just passed is invented work: {labels:?}"
        );
    }

    #[test]
    fn a_team_row_and_a_step_share_one_cursor() {
        let step = |command: &str| Step {
            command: command.into(),
            description: String::new(),
            runnable: true,
        };
        let update = |command: &str, actor: &str| TeamUpdate {
            age: "2m ago".into(),
            actor: actor.into(),
            text: "on the board".into(),
            unread: false,
            command: Some(command.into()),
            at: 0,
        };
        let mut app = App::new("s", false);
        app.home = Some(Home {
            steps: vec![step("/kg index"), step("/search")],
            team: vec![
                update("/teams inbox", "sam"),
                update("/teams tasks", "board"),
            ],
            ..Home::default()
        });

        // The brief opens on the next workspace step, not on the board.
        app.home_reset_cursor();
        assert_eq!(app.home_command().as_deref(), Some("/kg index"));

        // Numbers keep addressing `suggested`: the rows have chips, the team
        // rows do not.
        app.home_jump(1);
        assert_eq!(app.home_command().as_deref(), Some("/kg index"));
        app.home_jump(2);
        assert_eq!(app.home_command().as_deref(), Some("/search"));

        // The arrows walk into the team rows, and Enter there opens the
        // matching view: /search, /kg index, the board, the inbox.
        app.home_move(-1);
        assert_eq!(app.home_command().as_deref(), Some("/kg index"));
        app.home_move(-1);
        assert_eq!(app.home_command().as_deref(), Some("/teams tasks"));
        app.home_move(-1);
        assert_eq!(app.home_command().as_deref(), Some("/teams inbox"));
        app.home_move(1);
        assert_eq!(app.home_command().as_deref(), Some("/teams tasks"));
    }

    #[test]
    fn followups_are_sanitized_and_deduplicated() {
        let facts = TurnFacts {
            tools: Vec::new(),
            writes: vec!["/ws/a\u{1b}[31m.rs".into(), "/ws/a.rs".into()],
        };
        let items = derive_followups(&facts);
        for item in &items {
            assert!(
                !item.label.chars().any(char::is_control),
                "{:?}",
                item.label
            );
            assert!(
                !item.prompt.chars().any(char::is_control),
                "{:?}",
                item.prompt
            );
        }
        let mut labels: Vec<String> = items.iter().map(|item| item.label.clone()).collect();
        labels.sort();
        labels.dedup();
        assert_eq!(labels.len(), items.len(), "duplicate labels: {items:?}");
    }

    #[test]
    fn filling_a_followup_is_an_editable_draft_that_dismisses_the_buttons() {
        let mut app = App::new("s", false);
        app.push(EntryRole::User, "fix it");
        app.push(EntryRole::Answer, "a substantive answer with real content");
        let items = derive_followups(&TurnFacts {
            tools: vec![("cargo test".into(), true)],
            writes: vec!["/ws/src/main.rs".into()],
        });
        let prompt = items[0].prompt.clone();
        app.set_follow_ups(Some(1), items);
        assert!(app.follow_ups_visible());
        app.fill_follow_up(prompt.clone());
        assert_eq!(app.input, prompt, "the exact prompt reaches the composer");
        assert!(app.follow_ups.is_empty(), "buttons vanish once used");
        assert!(
            !app.pending_submit,
            "filling never submits on the person's behalf"
        );
    }

    #[test]
    fn a_clarification_question_turns_its_lettered_options_into_choices() {
        let answer = "What is the primary purpose of this hostel management system?\n\n\
                      A) Room bookings\n\
                      B) Resident records\n\
                      C) Billing\n\
                      E) Other";
        // A gap ends the menu: the contiguous prefix is still usable, and the
        // stray letter is not invented into a choice.
        let prefix: Vec<String> = clarification_choices(answer)
            .into_iter()
            .map(|item| item.label)
            .collect();
        assert_eq!(
            prefix,
            ["A) Room bookings", "B) Resident records", "C) Billing"]
        );

        // A closing sentence after the menu must not cost the person the menu.
        let answer = "What is the primary purpose of this hostel management system?\n\n\
                      A) Room bookings\n\
                      B) Resident records\n\
                      C) Other\n\n\
                      Pick the closest one.";
        let items = clarification_choices(answer);
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            ["A) Room bookings", "B) Resident records", "C) Other"]
        );
        assert!(items[0].submit, "a plain option is the whole answer");
        assert!(
            !items[2].submit,
            "Other must open a draft, not send the word"
        );
        assert_eq!(items[2].prompt, "Other: ");
    }

    #[test]
    fn ordinary_prose_never_becomes_a_menu() {
        for answer in [
            "How should attendance be tracked? Is it entry/exit monitoring or something else?",
            "The build fails because A) the lockfile is stale.",
            "A) only one option",
            "0) first\n1) second",
        ] {
            assert!(
                clarification_choices(answer).is_empty(),
                "offered choices for prose: {answer:?}"
            );
        }
        // Markdown list markers and bold letters still parse: models write all
        // three shapes for the same menu.
        let bold = "Which database?\n- **A)** SQLite\n- **B)** Postgres";
        let items = clarification_choices(bold);
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].prompt, "B) Postgres");
    }

    #[test]
    fn a_numbered_menu_is_offered_like_a_lettered_one() {
        // The model picks the list style; the person should not have to. This
        // is the shape the hostel question actually came back in.
        let answer = "How should I build the hostel management system?\n\n\
                      1) Mern\n\
                      2) python\n\
                      3) html\n\
                      4) describe on your own";
        let items = clarification_choices(answer);
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            ["1) Mern", "2) python", "3) html", "4) describe on your own"]
        );
        assert_eq!(items[0].prompt, "1) Mern");
        assert!(items[0].submit, "a plain option is the whole answer");
        assert!(
            !items[3].submit,
            "a write-your-own option must open a draft"
        );
        assert_eq!(items[3].prompt, "Other: ");
    }

    #[test]
    fn a_question_that_prints_its_options_in_parentheses_still_offers_them() {
        let answer = "What is the primary goal of the hostel management system \
                      (e.g., streamline room bookings, automate billing, manage \
                      resident records, or all of the above)?";
        let items = clarification_choices(answer);
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "1) streamline room bookings",
                "2) automate billing",
                "3) manage resident records",
                "4) all of the above",
            ]
        );
        assert!(items.iter().all(|item| item.submit));

        // One example is prose, not a menu.
        assert!(
            clarification_choices("How fast should the redraw be (e.g., under 100ms)?").is_empty()
        );
        // A menu on its own lines always beats an aside.
        let both = "Which stack (e.g., Rust, Go)?\nA) Rust\nB) Go";
        assert_eq!(clarification_choices(both)[0].label, "A) Rust");
    }

    #[test]
    fn a_question_that_lists_its_options_in_the_sentence_still_offers_them() {
        // The shape the hostel question actually came back in: the options are
        // inside the question, wrapped over several lines, and end with "or".
        let answer = "What's the primary purpose of this hostel management system?\n\
                      Is it for managing room assignments, resident records,\n\
                      billing, maintenance, or all of the above?";
        let items = clarification_choices(answer);
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "1) room assignments",
                "2) resident records",
                "3) billing",
                "4) maintenance",
                "5) all of the above",
            ]
        );
        assert!(items.iter().all(|item| item.submit));
        assert_eq!(items[0].prompt, "1) room assignments");

        // A custom answer stays a draft, exactly as on its own line.
        let custom = clarification_choices(
            "How should attendance be tracked? \
             Is it for room entry/exit, daily class attendance, or something else?",
        );
        assert_eq!(custom.len(), 3);
        assert_eq!(custom[2].prompt, "Other: ");
        assert!(!custom[2].submit);

        // A reason list is not a menu.
        assert!(
            clarification_choices(
                "Why does the build fail because of the lockfile, the cache, and the network?"
            )
            .is_empty()
        );
    }

    #[test]
    fn choosing_a_clarification_option_sends_it_without_typing() {
        let mut app = App::new("s", false);
        app.push(EntryRole::User, "ask me until you understand");
        app.push(
            EntryRole::Answer,
            "What is the main purpose?\n\nA) Room bookings\nB) Billing",
        );
        app.set_follow_ups(
            Some(1),
            clarification_choices("A) Room bookings\nB) Billing"),
        );
        assert!(app.follow_ups_visible());
        assert!(app.activate_follow_up(0));
        assert_eq!(app.input, "A) Room bookings");
        assert!(
            app.pending_submit,
            "picking a choice is the answer, so it is sent"
        );
        assert!(app.follow_ups.is_empty(), "the menu is not offered twice");
    }

    #[test]
    fn typing_dismisses_followups_but_never_steals_the_character() {
        let mut app = App::new("s", false);
        app.push(EntryRole::Answer, "a substantive answer with real content");
        app.set_follow_ups(
            Some(0),
            derive_followups(&TurnFacts {
                writes: vec!["/ws/src/main.rs".into()],
                ..TurnFacts::default()
            }),
        );
        assert!(!app.follow_ups.is_empty());
        app.insert_char('h');
        assert_eq!(app.input, "h");
        assert!(app.follow_ups.is_empty());
    }

    #[test]
    fn a_paste_is_an_edit_and_never_a_submit() {
        let mut app = App::new("s", false);
        app.insert_paste("a copied line\r\n");
        assert_eq!(app.input, "a copied line", "the copied line, not its Enter");
        assert!(!app.pending_submit, "pasting never sends the message");

        app.input.clear();
        app.cursor = 0;
        app.insert_paste("first\nsecond\n");
        assert_eq!(app.input, "first\nsecond", "inner newlines stay");
        assert!(!app.pending_submit);
    }

    /// The palette is a promise: anything it lists as runnable must resolve.
    /// Rows that still need an argument are skipped because the promise there
    /// is the form, not the verb.
    #[test]
    fn every_palette_command_without_arguments_resolves() {
        for item in crate::tui::overlays::command_rows::palette_items() {
            if !item.command.starts_with('/')
                || crate::tui::overlays::command_rows::needs_arguments(&item)
            {
                continue;
            }
            assert!(
                !matches!(parse_line(&item.command), Parsed::Unknown(_)),
                "the palette lists {:?} but the session cannot run it",
                item.command
            );
        }
    }

    #[test]
    fn a_typo_names_the_command_it_almost_typed() {
        // `/session` was removed in favour of the picker; a near miss now names
        // the one surface that exists.
        assert!(matches!(parse_line("/sesion"), Parsed::Unknown(ref message)
            if message.contains("did you mean /sessions")));
        assert!(matches!(parse_line("/session"), Parsed::Unknown(_)));
        assert!(matches!(parse_line("/palette"), Parsed::PaletteOverlay));
    }

    #[test]
    fn the_command_browser_is_reachable_by_name() {
        // `/commands` is a slash command like any other: it opens the overlay and
        // is never reported as unknown.
        assert!(matches!(parse_line("/commands"), Parsed::CommandsOverlay));
        assert!(matches!(
            parse_line("  /commands  "),
            Parsed::CommandsOverlay
        ));
    }

    #[test]
    fn review_hub_lines_open_the_tab_they_name() {
        use crate::tui::overlays::ReviewTab;
        let hub = |line: &str| match parse_line(line) {
            Parsed::ReviewOverlay(tab, input) => (tab, input),
            other => panic!("{line} did not open the review hub: {other:?}"),
        };
        assert_eq!(hub("/inbox"), (ReviewTab::Memories, None));
        assert_eq!(hub("/inbox dreams"), (ReviewTab::Dreams, None));
        assert_eq!(hub("/inbox drafts"), (ReviewTab::Dreams, None));
        assert_eq!(hub("/inbox consents"), (ReviewTab::Consents, None));
        assert_eq!(hub("/dreaming"), (ReviewTab::Dreams, None));
        assert_eq!(
            hub("/inbox consents {\"subject\":\"agent\"}").1.as_deref(),
            Some("{\"subject\":\"agent\"}")
        );
        assert_eq!(
            hub("/dreaming {\"drafts\":[]}").1.as_deref(),
            Some("{\"drafts\":[]}")
        );
    }

    #[test]
    fn a_bare_vault_command_opens_the_surface_and_a_word_is_a_subject() {
        assert!(matches!(
            parse_line("/vault"),
            Parsed::VaultOpen { subject: None }
        ));
        match parse_line("/vault auth") {
            Parsed::VaultOpen {
                subject: Some(subject),
            } => assert_eq!(subject, "auth"),
            other => panic!("{other:?}"),
        }
        // A known verb is still a verb: pointing the surface at a subject must
        // not shadow history, correct, forget, or the rest.
        assert!(matches!(
            parse_line("/vault history auth"),
            Parsed::Run(Verb::Vault(_))
        ));
        assert!(matches!(
            parse_line("/vault correct auth --summary pinned"),
            Parsed::Run(Verb::Vault(_))
        ));
        assert!(matches!(parse_line("/vault help"), Parsed::Usage(_)));
    }

    #[test]
    fn servers_and_watchers_name_the_shell_command_instead_of_freezing() {
        assert!(matches!(parse_line("/serve"), Parsed::Info(ref message)
            if message.contains("memnoth serve") && message.contains("--port 3030")));
        assert!(matches!(parse_line("/watch"), Parsed::Info(_)));
        assert!(matches!(
            parse_line("/watch --once"),
            Parsed::Run(Verb::Watch(_))
        ));
        assert!(matches!(parse_line("/kg serve"), Parsed::Info(_)));
    }

    #[test]
    fn verbs_parse_to_the_same_commands_the_cli_exposes() {
        assert!(matches!(
            parse_line("/kg status"),
            Parsed::Run(Verb::Kg(KgArgs {
                action: KgCommand::Status,
            }))
        ));
        assert!(matches!(
            parse_line("/vault init"),
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Init
            }))
        ));
        assert!(matches!(
            parse_line("/vault sync"),
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Sync {
                    project: None,
                    team: None
                }
            }))
        ));
        assert!(matches!(
            parse_line("/vault sync --project p1"),
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Sync {
                    project: Some(ref id),
                    team: None
                }
            })) if id == "p1"
        ));
        assert!(matches!(
            parse_line("/vault sync --team t1"),
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Sync {
                    project: None,
                    team: Some(ref id)
                }
            })) if id == "t1"
        ));
        assert!(matches!(
            parse_line("/vault sync --project p1 --team t1"),
            Parsed::Unknown(ref message) if message.contains("cannot be combined")
        ));
        assert!(matches!(
            parse_line("/doctor"),
            Parsed::Run(Verb::Doctor(_))
        ));
        assert!(matches!(
            parse_line("/mcp doctor"),
            Parsed::Run(Verb::Mcp(_))
        ));
        assert!(matches!(
            parse_line("/mcp activity"),
            Parsed::Run(Verb::Mcp(McpArgs {
                action: McpCommand::Activity { json: false }
            }))
        ));
        assert!(matches!(
            parse_line("/mcp refresh --clients cursor,codex --project p1 --team t1"),
            Parsed::Run(Verb::Mcp(McpArgs {
                action: McpCommand::Refresh {
                    ref clients,
                    ref project,
                    ref team,
                }
            })) if clients == &vec!["cursor".to_string(), "codex".to_string()]
                && project.as_deref() == Some("p1")
                && team.as_deref() == Some("t1")
        ));
        assert!(matches!(
            parse_line("/mcp token --project p1"),
            Parsed::Info(ref message) if message.contains("memnoth mcp token")
        ));
        assert!(matches!(parse_line(":q"), Parsed::Quit));
        assert!(matches!(parse_line("/help"), Parsed::Help));
        assert!(matches!(
            parse_line("/usage"),
            Parsed::UsageReport { json: false }
        ));
        assert!(matches!(
            parse_line("/usage --json"),
            Parsed::UsageReport { json: true }
        ));
        assert!(matches!(parse_line("/usage detail"), Parsed::Usage(_)));
    }

    /// Bare `/memory` opens the current-beliefs surface; with an argument it
    /// keeps the vault-status answer it gave before the surface existed.
    #[test]
    fn bare_memory_opens_the_overlay_and_an_argument_keeps_the_status_answer() {
        assert!(matches!(parse_line("/memory"), Parsed::MemoryOverlay));
        assert!(matches!(parse_line("/memory status"), Parsed::Memory));
        assert!(matches!(parse_line("/memory anything"), Parsed::Memory));
    }

    /// The cloud groups are typed from the prompt far more often than from a
    /// shell, so each one is checked here rather than only through the CLI parse.
    #[test]
    fn the_cloud_groups_parse_to_the_verbs_they_name() {
        assert!(matches!(
            parse_line("/projects"),
            Parsed::Run(Verb::Projects(ProjectsArgs {
                action: ProjectsCommand::List(_)
            }))
        ));
        assert!(matches!(
            parse_line("/projects create payments --visibility restricted"),
            Parsed::Run(Verb::Projects(ProjectsArgs {
                action: ProjectsCommand::Create(ProjectsCreateArgs { ref name, ref visibility, .. })
            })) if name == "payments" && visibility.as_deref() == Some("restricted")
        ));
        // A delete asks a yes/no question on stdin, which the session owns: the
        // flag has to be typed, and asking without it must say so.
        assert!(matches!(
            parse_line("/projects delete pr-1"),
            Parsed::Usage(ref message) if message.contains("--yes")
        ));
        assert!(matches!(
            parse_line("/projects delete pr-1 --yes"),
            Parsed::Run(Verb::Projects(ProjectsArgs {
                action: ProjectsCommand::Delete(ProjectsDeleteArgs { yes: true, .. })
            }))
        ));

        assert!(matches!(
            parse_line("/keys"),
            Parsed::Run(Verb::Keys(KeysArgs {
                action: KeysCommand::List(_)
            }))
        ));
        assert!(matches!(
            parse_line("/keys revoke k-1"),
            Parsed::Run(Verb::Keys(KeysArgs {
                action: KeysCommand::Revoke(KeysRevokeArgs { ref id, .. })
            })) if id == "k-1"
        ));
        // The secret is shown once, so minting opens a form that is never
        // written to the session file; the typed flag seeds it.
        assert!(matches!(
            parse_line("/keys create --name laptop"),
            Parsed::KeyCreate {
                name: Some(ref name),
                ..
            } if name == "laptop"
        ));

        assert!(matches!(parse_line("/org"), Parsed::OrganizationOverlay));
        assert!(matches!(
            parse_line("/org show"),
            Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::Show(_)
            }))
        ));
        assert!(matches!(
            parse_line("/org add-member dev@example.com --role admin"),
            Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::AddMember(OrgAddMemberArgs { ref email, ref role, .. })
            })) if email == "dev@example.com" && role.as_deref() == Some("admin")
        ));

        assert!(matches!(
            parse_line("/teams"),
            Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::List(_)
            }))
        ));
        assert!(matches!(
            parse_line("/teams members tm-1"),
            Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Members(TeamsMembersArgs { ref id, .. })
            })) if id == "tm-1"
        ));
        assert!(matches!(
            parse_line("/teams create platform"),
            Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Create(TeamsCreateArgs { ref name, .. })
            })) if name == "platform"
        ));
        // No id: the picker, because the id only exists in another answer.
        assert!(matches!(parse_line("/teams members"), Parsed::TeamsOverlay));
        assert!(matches!(
            parse_line("/teams members tm-1"),
            Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::Members(TeamsMembersArgs { ref id, .. })
            })) if id == "tm-1"
        ));
    }

    #[test]
    fn remember_accepts_a_bare_kind_flag_and_keeps_the_rest_as_the_fact() {
        let Parsed::Run(Verb::Vault(VaultArgs {
            action:
                VaultCommand::Remember {
                    name,
                    kind,
                    confidence,
                    entity_kind,
                    text,
                    ..
                },
        })) = parse_line("/vault remember auth --decision use httpOnly cookies")
        else {
            panic!("expected a remember verb");
        };
        assert_eq!(name, "auth");
        assert_eq!(kind, "decision");
        assert_eq!(confidence, None);
        assert_eq!(entity_kind, "concept");
        assert_eq!(text, ["use", "httpOnly", "cookies"].map(str::to_string));
    }

    #[test]
    fn remember_refuses_a_line_with_no_fact() {
        assert!(matches!(
            parse_line("/vault remember auth --kind decision"),
            Parsed::Usage(_)
        ));
    }

    #[test]
    fn flags_and_positionals_are_split_without_eating_the_value() {
        let Parsed::Run(Verb::Vault(VaultArgs {
            action: VaultCommand::AsOf { at, name, .. },
        })) = parse_line("/vault asof --at 2026-09-01 --name auth")
        else {
            panic!("expected asof");
        };
        assert_eq!(at.as_deref(), Some("2026-09-01"));
        assert_eq!(name.as_deref(), Some("auth"));

        let Parsed::Run(Verb::Kg(KgArgs {
            action: KgCommand::Search { query, limit },
        })) = parse_line("/kg search --limit 5 MemoryEngine")
        else {
            panic!("expected search");
        };
        assert_eq!(query, ["MemoryEngine"].map(str::to_string));
        assert_eq!(limit, 5);
    }

    #[test]
    fn cd_and_pwd_parse_as_user_only_session_verbs() {
        let Parsed::Run(Verb::Cd(args)) = parse_line("/cd my folder/with spaces") else {
            panic!("/cd must parse as a verb");
        };
        assert_eq!(args.path.as_deref(), Some("my folder/with spaces"));
        assert!(matches!(parse_line("/cd"), Parsed::Run(Verb::Cd(_))));
        assert!(matches!(parse_line("/pwd"), Parsed::Run(Verb::Pwd(_))));
        // A path in prose is still a question for the model, never a command.
        assert!(matches!(parse_line("cd ../other"), Parsed::Ask(_)));
    }

    #[test]
    fn search_and_model_are_commands_rather_than_questions() {
        match parse_line("/search who calls open_vault") {
            Parsed::Search(words) => {
                assert_eq!(words, ["who", "calls", "open_vault"].map(str::to_string));
            }
            other => panic!("expected a local search, got {other:?}"),
        }
        assert!(matches!(parse_line("/search"), Parsed::SearchOverlay));
        assert!(matches!(parse_line("/model"), Parsed::ModelsOverlay));
        assert!(matches!(parse_line("/models"), Parsed::ModelsOverlay));
        assert!(matches!(parse_line("/live"), Parsed::LiveOverlay));
        assert!(matches!(parse_line("/mcps"), Parsed::McpsOverlay));
        assert!(matches!(parse_line("/login"), Parsed::Login));
        assert!(matches!(parse_line("/logout"), Parsed::Logout));
        // `/context` opens its screen: the dispatch and overlay exist, so
        // the parse arm is what stands between the typed word and them.
        assert!(matches!(parse_line("/context"), Parsed::ContextOverlay));
        // `/whoami` runs the command line's verb rather than a second copy of
        // its output, so the two cannot drift.
        assert!(matches!(
            parse_line("/whoami"),
            Parsed::Run(Verb::Auth(AuthArgs {
                action: AuthCommand::Whoami(_)
            }))
        ));
    }

    #[test]
    fn a_plain_line_is_a_question_to_both_stores() {
        match parse_line("who calls open_vault") {
            Parsed::Ask(words) => {
                assert_eq!(words, ["who", "calls", "open_vault"].map(str::to_string));
            }
            other => panic!("expected an ask, got {other:?}"),
        }
    }

    #[test]
    fn an_unknown_command_says_so_instead_of_doing_nothing() {
        let Parsed::Unknown(message) = parse_line("/banana") else {
            panic!("expected an unknown command");
        };
        assert!(message.contains("/banana"));
        assert!(message.contains("/help"));
    }

    #[test]
    fn history_walks_back_to_the_draft_it_started_from() {
        let mut app = App::new("s", false);
        for line in ["one", "two", "three"] {
            app.input = line.to_string();
            app.cursor = line.chars().count();
            let taken = app.take_input();
            app.remember_history(&taken);
        }
        app.input = "draft".into();
        app.cursor = 5;

        app.history_prev();
        assert_eq!(app.input, "three");
        app.history_prev();
        assert_eq!(app.input, "two");
        app.history_prev();
        assert_eq!(app.input, "one");
        app.history_prev();
        assert_eq!(app.input, "one", "the oldest line is the stop");
        app.history_next();
        assert_eq!(app.input, "two");
        app.history_next();
        app.history_next();
        assert_eq!(
            app.input, "draft",
            "the draft comes back, not an empty line"
        );
    }

    #[test]
    fn streamed_pieces_coalesce_into_one_live_entry_each() {
        let mut app = App::new("s", false);
        // The raw tail is an opt-in view now; Auto draws only the compact
        // header while the turn is streaming.
        app.thinking_view = ThinkingView::Always;
        for piece in ["one ", "two ", "three"] {
            app.append_stream_delta(piece);
        }
        for piece in ["plan ", "check"] {
            app.append_reasoning_delta(piece);
        }
        let answers: Vec<&Entry> = app
            .entries
            .iter()
            .filter(|entry| entry.role == EntryRole::Answer)
            .collect();
        assert_eq!(answers.len(), 1, "one entry per turn");
        assert_eq!(answers[0].text, "one two three");
        assert!(answers[0].live);
        let thinking: Vec<&Entry> = app
            .entries
            .iter()
            .filter(|entry| entry.role == EntryRole::Thinking)
            .collect();
        assert_eq!(thinking.len(), 1);
        assert_eq!(thinking[0].text, "plan check");
        assert!(
            !thinking[0].expanded,
            "collapsed while thinking: header plus tail"
        );
        // The live collapsed form is the header plus the last three lines.
        let visual = app.visual_lines(96);
        let body: Vec<String> = visual
            .iter()
            .filter(|(role, _, header, _)| *role == EntryRole::Thinking && !*header)
            .map(|(_, line, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect();
        assert_eq!(body, vec!["plan check".to_string()]);
        app.collapse_thinking();
        assert!(
            !app.entries
                .iter()
                .find(|e| e.role == EntryRole::Thinking)
                .unwrap()
                .expanded
        );
        app.finish_stream();
        assert!(
            !app.entries
                .iter()
                .find(|e| e.role == EntryRole::Answer)
                .unwrap()
                .live
        );
        // The visual form: a collapsed block is one header line.
        let visual = app.visual_lines(72);
        let headers: Vec<_> = visual
            .iter()
            .filter(|(role, _, header, _)| *role == EntryRole::Thinking && *header)
            .collect();
        assert_eq!(headers.len(), 1);
    }

    #[test]
    fn finish_stream_settles_thinking_without_dropping_it() {
        let mut app = App::new("s", false);
        app.append_reasoning_delta("thinking before the cancel");
        assert!(
            app.entries
                .iter()
                .any(|entry| entry.role == EntryRole::Thinking && entry.live)
        );

        app.finish_stream();

        let thought = app
            .entries
            .iter()
            .find(|entry| entry.role == EntryRole::Thinking)
            .expect("a cancelled turn keeps its reasoning");
        assert!(!thought.live, "the thinking row must stop ticking");
        assert!(thought.duration_ms.is_some(), "a final duration is stamped");
        assert!(
            thought.text.contains("thinking before the cancel"),
            "the words stay in the entry for the detail path"
        );
        // The compact settled header is one row; the raw block is not spilled
        // into the transcript, but ctrl-r opens the same stored entry.
        let visual = app.visual_lines(96);
        let headers: Vec<String> = visual
            .iter()
            .filter(|(role, _, header, _)| *role == EntryRole::Thinking && *header)
            .map(|(_, line, _, _)| line.to_string())
            .collect();
        assert_eq!(headers.len(), 1, "one settled header: {visual:?}");
        assert!(
            headers[0].starts_with("Thought for"),
            "a failed turn shows a settled duration, not a live tick: {:?}",
            headers[0]
        );
        assert!(
            !visual
                .iter()
                .any(|(role, _, header, _)| *role == EntryRole::Thinking && !*header),
            "no raw reasoning tail on a failed turn"
        );
        app.toggle_thinking();
        assert!(
            app.visual_lines(96)
                .iter()
                .any(|(role, _, header, _)| *role == EntryRole::Thinking && !*header),
            "ctrl-r still opens the preserved reasoning"
        );
    }

    #[test]
    fn repeated_reasoning_headers_collapse_and_auto_shows_no_raw_tail() {
        let mut app = App::new("s", false);
        // Two phases settling at the same rounded time with the same opening
        // clause — what a tool-heavy turn used to print twice.
        for _ in 0..2 {
            app.append_reasoning_delta("We need to respond according to the guidelines.");
            app.finish_reasoning();
            // A new phase after a tool retires the old stream pointer.
            app.stream_think = None;
        }
        let now = crate::session::now_ms();
        for entry in app
            .entries
            .iter_mut()
            .filter(|e| e.role == EntryRole::Thinking)
        {
            entry.at_ms = now - 6_600;
            entry.duration_ms = Some(6_600);
        }
        // A settled phase no longer shows a raw tail under auto, even while the
        // surrounding turn is still running.
        app.busy = true;
        let visual = app.visual_lines(96);
        let headers: Vec<String> = visual
            .iter()
            .filter(|(role, _, header, _)| *role == EntryRole::Thinking && *header)
            .map(|(_, line, _, _)| line.to_string())
            .collect();
        assert_eq!(
            headers.len(),
            1,
            "the same duration and gist are drawn once: {visual:?}"
        );
        assert!(
            headers[0].contains("Thought for 13s") && headers[0].contains("2 phases"),
            "one compact header carries the summed turn duration and phase count: {:?}",
            headers[0]
        );
        assert!(
            !visual
                .iter()
                .any(|(role, _, header, _)| *role == EntryRole::Thinking && !*header),
            "auto never spills raw reasoning into the transcript: {visual:?}"
        );

        // Always is unchanged: the tail is an explicit opt-in.
        app.thinking_view = ThinkingView::Always;
        assert!(
            app.visual_lines(96)
                .iter()
                .any(|(role, _, header, _)| *role == EntryRole::Thinking && !*header),
            "always still shows a tail"
        );
    }

    #[test]
    fn a_live_thinking_block_shows_a_three_line_tail_until_expanded() {
        // The collapsed stream view is a fixed-height window at the end of
        // the reasoning, not the whole of it: a preview that grows and
        // shrinks with the token count makes the screen jump.
        let mut app = App::new("s", false);
        // The default (auto) shows the live tail while reasoning arrives.
        assert_eq!(app.thinking_view, ThinkingView::Auto);
        app.append_reasoning_delta("first line\nsecond line\nthird line\nfourth line\nfifth line");
        // A fresh block is collapsed and live: the tail, not the whole.
        let visual = app.visual_lines(96);
        let body: Vec<String> = visual
            .iter()
            .filter(|(role, _, header, _)| *role == EntryRole::Thinking && !*header)
            .map(|(_, line, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect();
        assert_eq!(body.len(), 3, "the tail is three lines: {body:?}");
        assert_eq!(body[2], "fifth line");

        // Expanded, the whole block shows.
        app.toggle_thinking();
        let visual = app.visual_lines(96);
        let body: Vec<String> = visual
            .iter()
            .filter(|(role, _, header, _)| *role == EntryRole::Thinking && !*header)
            .map(|(_, line, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect();
        assert_eq!(body.len(), 5);

        // Settled after a person opened it: it stays open. Collapsing is the
        // default for a block nobody touched, not something that overwrites a
        // choice made while it streamed.
        app.finish_stream();
        let visual = app.visual_lines(96);
        let body: Vec<String> = visual
            .iter()
            .filter(|(role, _, header, _)| *role == EntryRole::Thinking && !*header)
            .map(|(_, line, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect();
        assert_eq!(body.len(), 5, "an opened block survives settling: {body:?}");
    }

    #[test]
    fn settled_reasoning_names_its_duration_without_repeating_itself() {
        let mut app = App::new("s", false);
        app.append_reasoning_delta("inspect the transcript state machine\nmore detail");
        let index = app.stream_think.expect("a live block");
        app.entries[index].at_ms = crate::session::now_ms() - 4_200;
        app.finish_reasoning();

        let duration = app.entries[index].duration_ms.expect("a frozen duration");
        assert!((4_000..5_000).contains(&duration), "{duration}ms");
        let visual = app.visual_lines(96);
        let header = visual
            .iter()
            .find(|(role, _, header, _)| *role == EntryRole::Thinking && *header)
            .map(|(_, line, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .expect("the settled header");
        assert!(header.contains("Thought for 4.2s"), "{header}");
        assert!(
            !header.contains("inspect the transcript"),
            "the full thought belongs in the block, not the header: {header}"
        );
        assert!(
            !visual
                .iter()
                .any(|(role, _, header, _)| *role == EntryRole::Thinking && !*header),
            "a settled block stays one row until asked for"
        );
    }

    #[test]
    fn one_blank_row_separates_reasoning_from_the_answer() {
        let mut app = App::new("s", false);
        app.append_reasoning_delta("inspect the transcript state machine\nmore detail");
        let index = app.stream_think.expect("a live block");
        app.entries[index].at_ms = crate::session::now_ms() - 1_800;
        app.finish_reasoning();
        app.push(
            EntryRole::Answer,
            "Not much - just hanging out in the terminal.",
        );

        let visual = app.visual_lines(96);
        let text = |line: &ratatui::text::Line<'_>| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        };
        let thinking = visual
            .iter()
            .position(|(role, _, header, _)| *role == EntryRole::Thinking && *header)
            .expect("reasoning header");
        let answer = visual
            .iter()
            .position(|(role, _, _, _)| *role == EntryRole::Answer)
            .expect("answer row");
        assert_eq!(
            answer,
            thinking + 2,
            "reasoning and answer share no adjacent rows: {visual:?}"
        );
        assert_eq!(visual[thinking + 1].0, EntryRole::Info);
        assert!(
            text(&visual[thinking + 1].1).is_empty(),
            "the separating row is blank"
        );
    }

    #[test]
    fn a_delegated_child_joins_the_deck_and_reports_in_chat() {
        use crate::provider::{SubagentEvent, SubagentKind};
        use crate::tui::agents::AgentStatus;

        let mut app = App::new("s", false);
        app.start_tool_call("0:call-1", "delegate");
        app.append_tool_input(
            "0:call-1",
            r#"{"name":"scout","task":"map the session endpoints"}"#,
        );
        assert!(
            app.entries[0].text.contains("Delegate scout"),
            "the tool row names the child: {}",
            app.entries[0].text
        );
        app.apply_subagent(
            SubagentEvent {
                run_id: "run-1".into(),
                name: "scout".into(),
                task: "map the session endpoints".into(),
                kind: SubagentKind::Started,
                detail: "delegated".into(),
                usage: None,
                at_ms: 1_000,
            },
            "session-1",
        );
        assert_eq!(
            app.entries.len(),
            1,
            "the delegate tool row becomes the child row; no duplicate start row"
        );
        assert_eq!(app.entries[0].role, EntryRole::Agent);
        assert!(app.entries[0].live);
        assert_eq!(app.entries[0].text, "map the session endpoints");
        assert_eq!(app.entries[0].tool_name.as_deref(), Some("scout"));
        assert_eq!(app.entries[0].agent_run_id.as_deref(), Some("run-1"));
        let live_visual = visual_texts(&app, 90).join("\n");
        assert!(live_visual.contains("Scout working"), "{live_visual}");
        assert!(
            live_visual.contains("map the session endpoints"),
            "{live_visual}"
        );
        assert_eq!(app.subagents[0].status, AgentStatus::Running);
        assert_eq!(
            crate::tui::agents::roster(&app)[0].status,
            AgentStatus::Running
        );

        app.apply_subagent(
            SubagentEvent {
                run_id: "run-1".into(),
                name: "scout".into(),
                task: "map the session endpoints".into(),
                kind: SubagentKind::Progress,
                detail: "reading src/tui/app.rs".into(),
                usage: None,
                at_ms: 2_000,
            },
            "session-1",
        );
        assert!(
            visual_texts(&app, 90)
                .join("\n")
                .contains("reading src/tui/app.rs"),
            "live progress names the step without replacing the task"
        );

        app.apply_subagent(
            SubagentEvent {
                run_id: "run-1".into(),
                name: "scout".into(),
                task: "map the session endpoints".into(),
                kind: SubagentKind::Returned,
                detail: "read 2 files · 1 proposal".into(),
                usage: Some(crate::provider::SubagentUsage {
                    tokens: 2_100,
                    usd: 0.0,
                    turns: 2,
                    tool_calls: 2,
                    estimated: true,
                }),
                at_ms: 5_200,
            },
            "session-1",
        );
        assert_eq!(app.subagents[0].status, AgentStatus::Done);
        // A late ToolDone for the delegate call must not resurrect the tool row
        // or overwrite the settled child card.
        app.finish_tool_call("0:call-1", "child finished", None);
        let report = app.entries.last().expect("the report row");
        assert_eq!(report.role, EntryRole::Agent);
        assert!(!report.live);
        assert_eq!(report.text, "map the session endpoints");
        let stats = report.stats.as_deref().expect("settled stats");
        assert!(stats.contains("4.2s"), "{stats}");
        assert!(stats.contains("~2.1k tok"), "{stats}");
        assert_eq!(report.tool_name.as_deref(), Some("scout"));
        let visual = visual_texts(&app, 90).join("\n");
        assert!(
            visual.contains("Scout finished · 4.2s · ~2.1k tok"),
            "settled delegation carries the child, the outcome and two stats: {visual}"
        );
        assert!(visual.contains("map the session endpoints"), "{visual}");
        let lines: Vec<String> = app
            .visual_lines(90)
            .iter()
            .map(|(_, line, _, _)| line.to_string())
            .collect();
        let header = lines
            .iter()
            .position(|line| line.contains("Scout finished"))
            .expect("header row");
        if header > 0 {
            assert_eq!(
                lines[header - 1],
                "",
                "air before the child block: {lines:?}"
            );
        }
        assert_eq!(
            lines[header + 1],
            "map the session endpoints",
            "the task sits on its own quiet line under the child header: {lines:?}"
        );
        assert_eq!(
            app.subagents[0].usage.map(|usage| usage.tokens),
            Some(2_100)
        );

        let roster = crate::tui::agents::roster(&app);
        assert_eq!(roster.len(), 1, "the child is visible in the Deck");
        assert_eq!(roster[0].agent_id, "run-1");
        assert_eq!(roster[0].status, AgentStatus::Done);
        assert!(roster[0].remote);
        assert!(
            roster[0]
                .activity
                .iter()
                .any(|line| line.contains("read 2 files"))
        );

        // The finish shimmer is a pure function of the settle clock and is
        // what keeps the frame loop drawing for its short budget.
        let mut fresh = App::new("s", false);
        fresh.motion = crate::motion::MotionPolicy {
            enabled: true,
            ..Default::default()
        };
        let now = crate::session::now_ms();
        fresh.apply_subagent(
            SubagentEvent {
                run_id: "run-2".into(),
                name: "explore".into(),
                task: "trace the callers".into(),
                kind: SubagentKind::Started,
                detail: "delegated".into(),
                usage: None,
                at_ms: now - 1_000,
            },
            "session-1",
        );
        fresh.apply_subagent(
            SubagentEvent {
                run_id: "run-2".into(),
                name: "explore".into(),
                task: "trace the callers".into(),
                kind: SubagentKind::Returned,
                detail: "three callers".into(),
                usage: None,
                at_ms: now,
            },
            "session-1",
        );
        assert!(
            fresh.animating(),
            "a fresh finish pulse keeps frames moving"
        );
        let settled = fresh
            .entries
            .iter()
            .find(|entry| entry.role == EntryRole::Agent)
            .expect("child row");
        assert!(
            settled
                .stats
                .as_deref()
                .is_some_and(|stats| stats.contains("1.0s")),
            "{:?}",
            settled.stats
        );
        assert_eq!(
            fresh
                .motion
                .agent_finish_glyph(std::time::Duration::from_millis(100)),
            "·",
            "the arrival shimmer starts with the sparkle frame"
        );
        assert_eq!(
            fresh
                .motion
                .agent_finish_glyph(crate::motion::AGENT_FINISH_ANIMATION),
            "↳",
            "it always lands on the quiet arrow"
        );
    }

    #[test]
    fn every_detail_can_be_opened_not_only_the_newest() {
        let mut app = App::new("s", false);
        app.append_reasoning_delta("first thought");
        app.finish_reasoning();
        app.push(EntryRole::Answer, "middle answer");
        app.append_reasoning_delta("second thought");
        app.finish_reasoning();

        app.toggle_all_details();
        assert!(
            app.entries
                .iter()
                .filter(|e| e.role == EntryRole::Thinking)
                .all(|e| e.expanded)
        );
        app.toggle_all_details();
        assert!(!app.entries.iter().any(|e| e.expanded));

        let first = app
            .entries
            .iter()
            .position(|e| e.role == EntryRole::Thinking)
            .expect("first thought");
        assert!(
            app.toggle_detail(first),
            "a historical header is addressable"
        );
        assert!(app.entries[first].expanded);
        assert!(
            app.entries
                .iter()
                .filter(|e| e.role == EntryRole::Thinking)
                .all(|e| e.expanded),
            "one turn summary opens every reasoning phase in its turn at once"
        );
    }

    #[test]
    fn tool_rows_name_their_target_and_the_result_that_matters() {
        let mut app = App::new("s", false);
        app.start_tool_call("turn-1:a", "read_file");
        app.append_tool_input("turn-1:a", r#"{"path":"src/tui/app.rs"}"#);
        assert_eq!(app.entries.last().unwrap().text, "Read src/tui/app.rs");

        app.finish_tool_call(
            "turn-1:a",
            "test result: ok. 148 passed; 0 failed; 0 ignored",
            None,
        );
        let text = &app.entries.last().unwrap().text;
        assert_eq!(text, "Read src/tui/app.rs · 148 passed");

        app.start_tool_call("turn-1:b", "edit_file");
        app.append_tool_input("turn-1:b", r#"{"path":"src/main.rs"}"#);
        app.finish_tool_call(
            "turn-1:b",
            "diff --git a/src/main.rs b/src/main.rs\n+added\n+two\n-removed",
            None,
        );
        assert_eq!(app.entries.last().unwrap().text, "Edit src/main.rs · +2 −1");
    }

    #[test]
    fn tool_calls_split_the_answer_into_chronological_segments() {
        let mut app = App::new("s", false);
        app.append_stream_delta("first part");
        app.push_tool("kg search x");
        app.append_stream_delta("second part");
        let answers: Vec<usize> = app
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.role == EntryRole::Answer)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(answers.len(), 2, "text after the tools is its own segment");
        assert_eq!(app.stream_answer_first, Some(answers[0]));
        assert_eq!(app.stream_answer, Some(answers[1]));
        // The tool row sits between the two segments, in the order it happened.
        assert!(answers[0] < 1 && answers[1] > 1);
        assert_eq!(app.entries[1].role, EntryRole::Tool);
    }

    #[test]
    fn reasoning_after_a_tool_gets_a_new_block_in_its_own_timeline_phase() {
        let mut app = App::new("s", false);
        app.append_reasoning_delta("reasoning before tool");
        app.append_stream_delta("answer before tool");
        app.push_tool("kg search first");
        // Some providers deliver a reasoning delta after the first answer
        // chunk of a phase. It still belongs before that phase's answer, but
        // after the tool and all earlier turn activity.
        app.append_stream_delta("answer after tool");
        app.append_reasoning_delta("reasoning after tool");

        let timeline: Vec<(EntryRole, &str)> = app
            .entries
            .iter()
            .map(|entry| (entry.role, entry.text.as_str()))
            .collect();
        assert_eq!(
            timeline,
            vec![
                (EntryRole::Thinking, "reasoning before tool"),
                (EntryRole::Answer, "answer before tool"),
                (EntryRole::Tool, "kg search first"),
                (EntryRole::Thinking, "reasoning after tool"),
                (EntryRole::Answer, "answer after tool"),
            ]
        );
    }

    #[test]
    fn each_tool_closes_its_reasoning_phase_without_mutating_earlier_blocks() {
        let mut app = App::new("s", false);
        app.append_reasoning_delta("inspect");
        app.push_tool("read file A");
        app.append_reasoning_delta("compare");
        app.push_tool("read file B");
        app.append_reasoning_delta("synthesize");

        let timeline: Vec<(EntryRole, &str)> = app
            .entries
            .iter()
            .map(|entry| (entry.role, entry.text.as_str()))
            .collect();
        assert_eq!(
            timeline,
            vec![
                (EntryRole::Thinking, "inspect"),
                (EntryRole::Tool, "read file A"),
                (EntryRole::Thinking, "compare"),
                (EntryRole::Tool, "read file B"),
                (EntryRole::Thinking, "synthesize"),
            ]
        );
    }

    #[test]
    fn a_stream_delta_never_yanks_the_reader_back_to_the_bottom() {
        let mut app = App::new("s", false);
        app.follow = false;
        app.scroll = 0;
        app.append_stream_delta("a token");
        app.append_stream_delta("more tokens");
        assert!(!app.follow, "scrolling up to read must survive the stream");
        assert_eq!(app.scroll, 0);
    }

    #[test]
    fn the_turn_summary_keeps_high_roi_fields_and_hides_plain_replies() {
        assert_eq!(
            turn_stats(17_000, 3, 24_000, false).as_deref(),
            Some("17s · 3 tools · 24.0k tok · evidence ▸")
        );
        assert_eq!(
            turn_stats(17_000, 0, 24_000, false),
            None,
            "a plain reply with no tools has no footer"
        );
        assert_eq!(
            turn_stats(1_500, 1, 1_200, false).as_deref(),
            Some("1.5s · 1 tool · 1.2k tok · evidence ▸")
        );
        assert_eq!(
            turn_stats(17_000, 0, 0, true).as_deref(),
            Some("17s · cut at token limit · evidence ▸"),
            "truncation stays visible even without tools"
        );
        assert_eq!(turn_stats(0, 0, 0, false), None);
        assert_eq!(
            turn_stats(90_000, 1, 12_300, false).as_deref(),
            Some("1m 30s · 1 tool · 12.3k tok · evidence ▸")
        );
        assert_eq!(
            turn_detail(17_000, 94, 3, 24_000, 1),
            "17s · 6 tok/s · 3 tools · 24.0k tokens · +1 belief"
        );
        assert_eq!(
            turn_detail(30_000, 500, 0, 0, 0),
            "30s · 17 tok/s",
            "no tools or tokens are omitted rather than printed as zero"
        );
    }

    #[test]
    fn composer_selection_replaces_cuts_and_undoes_like_an_editor() {
        let mut app = App::new("s", false);
        app.input = "hello brave world".into();
        app.cursor = 5;
        app.composer_anchor = Some(0);
        assert_eq!(app.selected_input().as_deref(), Some("hello"));
        app.insert_char('X');
        assert_eq!(app.input, "X brave world");
        assert_eq!(app.cursor, 1);
        assert!(app.undo_input());
        assert_eq!(app.input, "hello brave world");
        assert!(app.redo_input());
        assert_eq!(app.input, "X brave world");

        app.input = "hello brave world".into();
        app.cursor = 11;
        app.composer_anchor = Some(6);
        assert_eq!(app.cut_input_selection().as_deref(), Some("brave"));
        assert_eq!(app.input, "hello  world");
        assert_eq!(app.cursor, 6);

        app.undo_input();
        assert_eq!(app.input, "hello brave world");
    }

    #[test]
    fn composer_word_and_line_editing_shortcuts() {
        let mut app = App::new("s", false);
        app.input = "one two three".into();
        app.cursor = app.input.chars().count();
        app.delete_word_back();
        assert_eq!(app.input, "one two ");
        app.delete_word_forward();
        assert_eq!(app.input, "one two ");
        app.cursor = 4;
        app.delete_word_forward();
        assert_eq!(app.input, "one  ");
        app.undo_input();
        assert_eq!(app.input, "one two ");

        app.input = "line one\nline two".into();
        app.cursor = 13;
        app.move_line_home();
        assert_eq!(app.cursor, 9);
        app.move_line_end();
        assert_eq!(app.cursor, 17);
        app.move_word_left();
        assert_eq!(app.cursor, 14);
        app.move_word_right();
        assert_eq!(app.cursor, 17);

        app.cursor = 13;
        app.move_line_home_extend();
        assert_eq!(app.selected_input().as_deref(), Some("line"));
        app.clear_composer_selection();
        app.cursor = 13;
        app.delete_to_line_start();
        assert_eq!(app.input, "line one\n two");
        app.cursor = 9;
        app.delete_to_line_end();
        assert_eq!(app.input, "line one\n");

        app.input = "abcdef".into();
        app.cursor = 1;
        app.move_right_extend();
        app.move_right_extend();
        assert_eq!(app.selected_input().as_deref(), Some("bc"));
        app.move_left();
        assert_eq!(app.cursor, 1);
        assert!(app.composer_anchor.is_none());
        app.select_all_input();
        assert_eq!(app.selected_input().as_deref(), Some("abcdef"));
        app.clear_composer_selection();
        app.cursor = 1;
        app.move_word_right_extend();
        assert_eq!(app.selected_input().as_deref(), Some("bcdef"));
        app.clear_composer_selection();
    }

    #[test]
    fn composer_pointer_covers_the_whole_box_and_double_click_selects_a_word() {
        let mut app = App::new("s", false);
        app.input = "hello world".into();
        app.cursor = 11;
        app.set_composer_geometry(2, 10, 40, 0, 3);
        // The prompt gutter belongs to the box: a press there starts its row.
        assert_eq!(app.composer_char_at_pointer(0, 10), Some(0));
        // Past the row's last letter, still inside the box.
        assert_eq!(app.composer_char_at_pointer(30, 10), Some(11));
        // A blank row under the text is the end of the draft.
        assert_eq!(app.composer_char_at_pointer(5, 12), Some(11));
        // Below the box is not the composer at all.
        assert_eq!(app.composer_char_at_pointer(5, 13), None);

        // One press places the cursor exactly, with no range selected.
        assert!(app.click_composer_mouse(8, 10, 1_000));
        assert_eq!(app.cursor, 6);
        assert!(app.composer_selection_range().is_none());
        // A second press on that cell inside the double-click window selects
        // the whole word under it.
        assert!(app.click_composer_mouse(8, 10, 1_200));
        assert_eq!(app.composer_selection_range(), Some((6, 11)));
        assert_eq!(app.selected_input().as_deref(), Some("world"));
        // A press after the window is a fresh click again.
        assert!(app.click_composer_mouse(4, 10, 3_000));
        assert_eq!(app.cursor, 2);
        assert!(app.composer_selection_range().is_none());
    }

    #[test]
    fn composer_pointer_maps_cells_to_character_indices_across_wraps_and_lines() {
        let mut app = App::new("s", false);
        app.input = "hello\nworld".into();
        app.set_composer_geometry(2, 10, 20, 0, 2);
        assert_eq!(app.composer_char_at_pointer(2, 10), Some(0));
        assert_eq!(app.composer_char_at_pointer(4, 10), Some(2));
        assert_eq!(app.composer_char_at_pointer(2, 11), Some(6));
        assert_eq!(app.composer_char_at_pointer(7, 11), Some(11));
        assert_eq!(app.composer_char_at_pointer(2, 12), None);
        assert!(app.begin_composer_mouse_selection(2, 10));
        app.extend_composer_mouse_selection(7, 11);
        assert_eq!(
            app.finish_composer_mouse_selection().as_deref(),
            Some("hello\nworld")
        );
        assert!(app.composer_anchor.is_none());
    }

    #[test]
    fn auto_thinking_preview_hides_its_tail_once_settled() {
        let mut app = App::new("s", false);
        assert_eq!(app.thinking_view, ThinkingView::Auto);
        app.append_reasoning_delta("first line\nsecond line\nthird line\nfourth line");
        assert!(
            app.visual_lines(96)
                .iter()
                .any(|(role, _, header, _)| *role == EntryRole::Thinking && !*header),
            "live auto reasoning shows its tail"
        );
        app.finish_stream();
        assert!(
            !app.visual_lines(96)
                .iter()
                .any(|(role, _, header, _)| *role == EntryRole::Thinking && !*header),
            "settled auto reasoning collapses to the header"
        );
    }

    #[test]
    fn the_pace_line_follows_its_answer() {
        let mut app = App::new("s", false);
        app.append_stream_delta("the answer");
        let index = app.stream_answer.unwrap();
        app.entries[index].stats = Some("17s · 3 tools · 6 tok/s".to_string());
        app.finish_stream();
        let visual = app.visual_lines(96);
        let texts: Vec<String> = visual
            .iter()
            .map(|(_, line, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect();
        let position = texts
            .iter()
            .position(|text| text == "the answer")
            .expect("the answer renders");
        // The pace gets its own row of air, so it is the next non-blank row
        // after the answer rather than the immediate neighbour.
        let stats = texts
            .iter()
            .skip(position + 1)
            .find(|text| !text.trim().is_empty())
            .expect("the pace line renders");
        assert_eq!(stats, "17s · 3 tools · 6 tok/s");
    }

    #[test]
    fn a_person_who_opens_the_reasoning_keeps_it_open() {
        // `finish_reasoning` used to clear `expanded`, so every answer token
        // slammed a block the person had just opened. Collapsing is a default,
        // not a recurring enforcement.
        let mut app = App::new("s", false);
        app.append_reasoning_delta("The cap moved because upstream raised the timeout");
        app.toggle_thinking();
        assert!(app.entries[0].expanded, "ctrl-r opens the newest block");
        app.collapse_thinking();
        assert!(app.entries[0].expanded, "a default must not undo a choice");
        app.collapse_thinking();
        assert!(app.entries[0].expanded, "and it stays opened");
        assert!(!app.entries[0].live, "it still stops being live");
        assert!(
            app.entries[0].duration_ms.is_some(),
            "the duration is frozen once, not re-read every frame"
        );
    }

    #[test]
    fn a_turn_without_an_answer_keeps_its_reasoning_but_settles_the_header() {
        // A failed or stopped turn has no artifact to explain it, so the raw
        // reasoning stays in the entry for the detail path. It is no longer
        // spilled into the transcript under a still-ticking live header.
        let mut app = App::new("s", false);
        app.turn_started_ms = crate::session::now_ms();
        app.append_reasoning_delta("I should check the graph before editing");
        app.finish_stream();
        assert!(
            !app.entries[0].expanded,
            "one compact settled header, not raw reasoning on screen"
        );
        assert!(!app.entries[0].live, "the duration stops ticking");
        assert!(
            app.entries[0]
                .text
                .contains("I should check the graph before editing"),
            "the words are preserved, not deleted"
        );

        // With an answer, the default holds and the block tucks away.
        let mut answered = App::new("s", false);
        answered.turn_started_ms = crate::session::now_ms();
        answered.append_reasoning_delta("I should check the graph before editing");
        answered.append_stream_delta("The graph says two callers.");
        answered.finish_stream();
        assert!(!answered.entries[0].expanded, "the answer is the artifact");
    }

    #[test]
    fn the_collapsed_header_quotes_what_the_reasoning_was_about() {
        // A duration says what reasoning cost; the opening clause says whether
        // opening it is worth anything. It is quoted, never summarised.
        let mut app = App::new("s", false);
        app.append_reasoning_delta(
            "# Plan\n\nThe retry cap moved because upstream raised the gateway timeout. Because \
             of that, the open version answers 5 for every window, while the closed one keeps \
             the reason and still answers 3, so asof is unaffected.",
        );
        app.finish_reasoning();
        let header = app.visual_lines(96)[0].1.to_string();
        assert!(header.starts_with("Thought for"), "{header}");
        assert!(
            header.contains("The retry cap moved because upstream raised the gateway timeout."),
            "{header}"
        );
        assert!(!header.contains('#'), "markdown is stripped: {header}");
        assert!(
            !header.contains("asof is unaffected"),
            "one clause is the budget: {header}"
        );
    }

    #[test]
    fn a_visible_body_is_not_previewed_in_its_own_header() {
        // `always` puts the tail under the header; a gist on top of it would be
        // the same block printed twice on one screen.
        let mut app = App::new("s", false);
        app.thinking_view = ThinkingView::Always;
        app.append_reasoning_delta(
            "The retry cap moved because upstream raised the gateway timeout. The open version \
             answers 5 for every window while the closed one keeps the reason.",
        );
        app.finish_reasoning();
        let visual = app.visual_lines(96);
        let header = visual[0].1.to_string();
        assert!(header.contains("Thought for"), "{header}");
        assert!(
            !header.contains("retry cap"),
            "a visible body needs no preview: {header}"
        );
        assert!(visual.len() > 1, "the tail is under the header");
    }

    #[test]
    fn the_thinking_view_decides_when_a_body_is_shown() {
        let mut app = App::new("s", false);
        app.append_reasoning_delta("A live thought that is long enough to wrap");
        assert_eq!(
            app.visual_lines(60).len(),
            2,
            "auto previews the live tail under the header"
        );

        app.thinking_view = ThinkingView::Never;
        assert_eq!(app.visual_lines(60).len(), 1, "never hides live reasoning");

        app.thinking_view = ThinkingView::Always;
        app.finish_reasoning();
        assert_eq!(
            app.visual_lines(60).len(),
            2,
            "always keeps the tail after the turn"
        );

        app.thinking_view = ThinkingView::Auto;
        assert_eq!(app.visual_lines(60).len(), 1, "auto tucks it once settled");
    }

    #[test]
    fn a_search_is_counted_in_the_fold_instead_of_vanishing() {
        // The fold matched the literal text "Search ", which the label producer
        // never writes, so a burst of searches counted as plain steps. The
        // count now comes from the provider's tool name.
        let mut app = App::new("s", false);
        for (id, name) in [("c1", "kg_search"), ("c2", "kg_search")] {
            app.start_tool_call(id, name);
            app.finish_tool_call(id, "ok", None);
        }
        let text: String = app
            .visual_lines(96)
            .iter()
            .map(|(_, line, _, _)| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("2 steps · 2 searches"), "{text}");
    }

    #[test]
    fn a_running_tool_row_reports_its_age() {
        let mut app = App::new("s", false);
        app.push_tool("kg search x");
        let visual = app.visual_lines(72);
        let text: String = visual
            .iter()
            .map(|(_, line, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("0s"), "{text}");
        app.resolve_tools(0);
        let visual = app.visual_lines(72);
        let text: String = visual
            .iter()
            .map(|(_, line, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!text.contains("0s"), "resolved rows stop ageing: {text}");
    }

    #[test]
    fn legacy_tool_burst_is_never_marked_success_without_results() {
        let mut app = App::new("s", false);
        app.push_tool("kg status");
        app.push_tool("read file {\"path\":\"Cargo.toml\"}");
        app.push_tool("read file {\"path\":\"README.md\"}");
        let active = app.visual_lines(96);
        let active_text = active
            .iter()
            .map(|(_, line, _, _)| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            active_text.contains("Reading README.md · +2 steps"),
            "{active_text}"
        );
        assert_eq!(active.len(), 1, "a running burst occupies one row");

        app.resolve_tools(0);
        let done = app.visual_lines(96);
        assert_eq!(done.len(), 1, "finished work stays one calm summary row");
        assert!(
            done[0].1.to_string().contains("3 interrupted"),
            "interrupted calls are named, never marked success: {}",
            done[0].1
        );
        assert!(
            app.entries
                .iter()
                .all(|entry| entry.role == EntryRole::ToolInterrupted)
        );
        assert!(app.toggle_detail(0), "opening the summary restores rows");
        let opened = app.visual_lines(96);
        assert_eq!(opened.len(), 4, "summary plus each unresolved call");
        assert!(
            opened
                .iter()
                .skip(1)
                .all(|(_, line, _, _)| line.to_string().contains("result not observed"))
        );
    }

    #[test]
    fn parallel_tool_results_settle_only_their_correlated_rows() {
        let mut app = App::new("s", false);
        app.start_tool_call("turn-1:a", "read_file");
        app.start_tool_call("turn-1:b", "kg_search");
        app.finish_tool_call("turn-1:b", "secret result", None);
        app.finish_tool_call("turn-1:a", "file contents", None);

        assert_eq!(app.entries[0].role, EntryRole::ToolDone);
        assert_eq!(app.entries[1].role, EntryRole::ToolDone);
        assert!(!app.entries[0].text.contains("file contents"));
        assert!(!app.entries[1].text.contains("secret result"));
        let rendered = app.visual_lines(120);
        assert_eq!(rendered.len(), 1, "finished work folds into one row");
        assert!(
            rendered[0].1.to_string().contains("2 steps"),
            "{rendered:?}"
        );
        assert!(app.toggle_detail(0), "the summary is addressable");
        let opened = app.visual_lines(120);
        assert_eq!(opened.len(), 3, "summary header plus each call row");
    }

    #[test]
    fn duplicate_starts_orphan_results_and_duplicate_results_are_ignored() {
        let mut app = App::new("s", false);
        app.finish_tool_call("orphan", "must not appear", None);
        app.start_tool_call("turn-1:x", "kg_status");
        app.start_tool_call("turn-1:x", "duplicate");
        app.finish_tool_call("turn-1:x", "observed", None);
        app.finish_tool_call("turn-1:x", "late duplicate", Some("late failure"));

        assert_eq!(app.entries.len(), 1);
        assert_eq!(app.entries[0].role, EntryRole::ToolDone);
        assert!(!app.entries[0].text.contains("observed"));
        assert!(!app.entries[0].text.contains("late"));
    }

    #[test]
    fn cancellation_marks_unobserved_calls_and_late_results_cannot_upgrade_them() {
        let mut app = App::new("s", false);
        app.start_tool_call("turn-1:x", "shell");
        app.interrupt_tool_calls();
        app.finish_tool_call("turn-1:x", "late output", None);

        assert_eq!(app.entries[0].role, EntryRole::ToolInterrupted);
        assert!(app.entries[0].text.contains("result not observed"));
        assert!(!app.entries[0].text.contains("late output"));
    }

    #[test]
    fn provider_ids_reused_in_later_turns_remain_distinct() {
        let mut app = App::new("s", false);
        app.start_tool_call("turn-1:call-1", "first");
        app.finish_tool_call("turn-1:call-1", "done", None);
        app.start_tool_call("turn-2:call-1", "second");
        // A late result scoped to turn one cannot settle turn two.
        app.finish_tool_call("turn-1:call-1", "late", None);
        assert_eq!(app.entries[0].role, EntryRole::ToolDone);
        assert_eq!(app.entries[1].role, EntryRole::Tool);
        app.finish_tool_call("turn-2:call-1", "done", None);
        assert_eq!(app.entries[1].role, EntryRole::ToolDone);
    }

    #[test]
    fn consecutive_duplicates_do_not_fill_the_history() {
        let mut app = App::new("s", false);
        app.remember_history("same");
        app.remember_history("same");
        app.remember_history("other");
        assert_eq!(app.history, ["same", "other"].map(str::to_string));
    }

    #[test]
    fn the_cursor_edits_by_character_not_byte() {
        let mut app = App::new("s", false);
        for ch in "héllo".chars() {
            app.insert_char(ch);
        }
        assert_eq!(app.input, "héllo");
        app.move_home();
        app.insert_char('›');
        assert_eq!(app.input, "›héllo");
        app.move_end();
        app.backspace();
        assert_eq!(app.input, "›héll");
        app.move_home();
        app.delete();
        assert_eq!(app.input, "héll");
    }

    #[test]
    fn scrolling_clamps_to_the_last_page_and_follows_new_output() {
        let mut app = App::new("s", false);
        for index in 0..30 {
            app.push(EntryRole::Answer, format!("line {index}"));
        }
        app.set_viewport(20, 5);
        assert!(app.follow);
        app.to_bottom();
        let max = app.max_scroll();
        assert!(max > 0);

        app.page_up();
        assert!(!app.follow);
        assert_eq!(app.scroll, max.saturating_sub(5));

        app.page_down();
        assert!(app.follow, "scrolling past the end resumes following");

        app.follow = false;
        app.scroll = 0;
        app.push(EntryRole::Answer, "newest");
        assert!(!app.follow, "new agent output must not yank a reader back");
        assert_eq!(app.scroll, 0);
        app.push(EntryRole::User, "my turn");
        assert!(app.follow, "the person's own turn does snap to the bottom");
    }

    /// Following must leave the newest line inside the viewport: the slice the
    /// screen draws starts at `scroll` and must end on the last visual line.
    #[test]
    fn the_newest_visual_line_is_inside_the_viewport() {
        let mut app = App::new("s", false);
        for index in 0..40 {
            app.push(EntryRole::Answer, format!("filler line {index:02}"));
        }
        app.push(
            EntryRole::Answer,
            "**Temporal vault**\n\nA belief is a claim with a date it became true, never a \
             fact that floats free of one.\n\n- Impact analysis — what breaks if you change a \
             symbol, which is exactly the question this sentence is long enough to have to \
             answer across several wrapped lines before it finally ends here (`kg_impact`)\n\
             - Read files directly with line ranges\n\n`kg_impact_status` is one name, never italics.",
        );
        app.set_viewport(83, 36);
        app.to_bottom();

        let visual = app.visual_lines(app.view_width);
        assert_eq!(
            app.scroll + app.view_height,
            visual.len(),
            "the followed slice must end on the last line"
        );
    }

    /// The wheel is a small step, not a page, and it leaves following off so the
    /// next answer cannot yank the view back.
    #[test]
    fn the_wheel_moves_a_few_lines_and_stops_following() {
        let mut app = App::new("s", false);
        for index in 0..30 {
            app.push(EntryRole::Answer, format!("line {index}"));
        }
        app.set_viewport(20, 5);
        app.to_bottom();
        let max = app.max_scroll();
        assert!(max > 3);

        app.wheel(3, true);
        assert!(!app.follow, "the wheel stops following");
        assert_eq!(app.scroll, max - 3);

        app.wheel(3, false);
        assert_eq!(app.scroll, max);
        assert!(app.follow, "scrolling to the end resumes following");

        // Past the top is the top, not a negative offset.
        app.wheel(3, true);
        app.wheel(1000, true);
        assert_eq!(app.scroll, 0);
    }

    #[test]
    fn wrapping_preserves_paragraphs_and_never_overflows() {
        let lines = wrap_text("alpha beta gamma\n\nsecond paragraph", 10);
        assert_eq!(lines[0], "alpha beta");
        assert!(lines.iter().all(|line| line.chars().count() <= 10));
        assert!(lines.iter().any(String::is_empty), "blank lines survive");

        let long = wrap_text("supercalifragilisticexpialidocious", 8);
        assert_eq!(long.concat(), "supercalifragilisticexpialidocious");
        assert!(long.iter().all(|line| line.chars().count() <= 8));

        // A zero-width pane is legal during a resize; it must not loop or panic.
        assert!(!wrap_text("anything", 0).is_empty());
    }

    #[test]
    fn a_resumed_session_seeds_the_transcript_in_order() {
        let session = Session::from_rows(
            "payments",
            "memnoth-local",
            [
                (Role::User, "first".to_string()),
                (Role::Assistant, "second".to_string()),
            ],
        );
        let mut app = App::new("payments", true);
        app.seed(&session);
        assert_eq!(app.entries.len(), 2);
        assert_eq!(app.entries[0].role, EntryRole::User);
        assert_eq!(app.entries[1].text, "second");
    }

    #[test]
    fn a_resumed_session_restores_the_delegated_fleet() {
        let mut session = Session::from_rows(
            "payments",
            "memnoth-local",
            [(Role::User, "audit auth".to_string())],
        );
        session.subagents.push(memnoth_session::SubagentRecord {
            record: memnoth_session::SubagentRecord::KIND.to_string(),
            agent_id: "run-1".to_string(),
            parent_id: None,
            root_id: None,
            session_id: Some("payments".to_string()),
            role: "sentinel".to_string(),
            task: "audit auth".to_string(),
            status: "running".to_string(),
            spawn_seq: 1,
            depth: 1,
            model: Some("m".to_string()),
            worktree: None,
            unread: true,
            remote: true,
            activity: vec!["tool: read_file src/auth.rs".to_string()],
            usage: Some(memnoth_session::SubagentUsageRecord {
                tokens: 1_200,
                usd: 0.0,
                turns: 1,
                tool_calls: 1,
                estimated: false,
            }),
            started_ms: Some(1_000),
            finished_ms: None,
            current: Some("reading src/auth.rs".to_string()),
        });

        let mut app = App::new("payments", true);
        app.seed(&session);

        assert_eq!(app.subagents.len(), 1);
        assert_eq!(app.subagents[0].role, "sentinel");
        // This process cannot own a run it did not start, so it is shown
        // honestly as orphaned instead of spinning forever.
        assert_eq!(
            app.subagents[0].status,
            crate::tui::agents::AgentStatus::Orphaned
        );
        assert_eq!(app.subagents[0].usage.unwrap().tokens, 1_200);

        app.subagents[0]
            .activity
            .push("returned: no findings".to_string());
        app.sync_subagents(&mut session);
        assert_eq!(session.subagents[0].activity.len(), 2);
        assert_eq!(session.subagents[0].status, "orphaned");
    }

    #[test]
    fn a_named_theme_applies_instead_of_opening_the_picker() {
        assert!(matches!(
            parse_line("/theme kanagawa"),
            Parsed::ThemePalette(crate::tui::theme::Palette::Kanagawa)
        ));
        assert!(matches!(
            parse_line("/themes rose-pine-dawn"),
            Parsed::ThemePalette(crate::tui::theme::Palette::RosePineDawn)
        ));
        assert!(matches!(parse_line("/theme"), Parsed::ThemePicker));
    }

    #[test]
    fn the_cloud_groups_parse_to_the_verbs_the_cli_exposes() {
        assert!(matches!(
            parse_line("/org members"),
            Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::Members(_)
            }))
        ));
        // A bare group means its read: the answer people want from `/org` and
        // `/projects` is the list, not a usage line.
        assert!(matches!(
            parse_line("/teams"),
            Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::List(_)
            }))
        ));
        assert!(matches!(
            parse_line("/projects"),
            Parsed::Run(Verb::Projects(ProjectsArgs {
                action: ProjectsCommand::List(_)
            }))
        ));
        assert!(matches!(
            parse_line("/keys list"),
            Parsed::Run(Verb::Keys(KeysArgs {
                action: KeysCommand::List(_)
            }))
        ));
    }

    #[test]
    fn every_org_configuration_verb_parses_from_the_session() {
        for line in [
            "/org sso",
            "/org seats",
            "/org ip-clause",
            "/org dpa-clause",
        ] {
            assert!(
                matches!(parse_line(line), Parsed::Run(Verb::Org(_))),
                "{line} did not reach the org command"
            );
        }
        assert!(matches!(
            parse_line("/org extension-install acme/tools"),
            Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::ExtensionInstall(OrgExtensionInstallArgs { ref spec })
            })) if spec == "acme/tools"
        ));
        assert!(matches!(
            parse_line("/org extension-uninstall acme"),
            Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::ExtensionUninstall(OrgExtensionUninstallArgs { ref name })
            })) if name == "acme"
        ));
        assert!(matches!(
            parse_line("/org namespace"),
            Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::Namespace(OrgNamespaceArgs {
                    action: OrgNamespaceAction::Show
                })
            }))
        ));
        assert!(matches!(
            parse_line("/org namespace show"),
            Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::Namespace(OrgNamespaceArgs {
                    action: OrgNamespaceAction::Show
                })
            }))
        ));
        assert!(matches!(
            parse_line("/org namespace set acme"),
            Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::Namespace(OrgNamespaceArgs {
                    action: OrgNamespaceAction::Set { ref name }
                })
            })) if name == "acme"
        ));
        assert!(matches!(
            parse_line("/org namespace set"),
            Parsed::Usage(ref message) if message.contains("namespace set")
        ));
    }

    #[test]
    fn team_provenance_carries_its_limit() {
        let Parsed::Run(Verb::Teams(TeamsArgs {
            action: TeamsCommand::Provenance(args),
        })) = parse_line("/teams provenance --limit 5")
        else {
            panic!("expected provenance to reach the teams verb");
        };
        assert_eq!(args.limit, Some(5));
    }

    /// `use` is the verb that files this machine's sessions, so both of its
    /// shapes have to reach the CLI: an id to store, and `--clear` to stop.
    #[test]
    fn the_project_use_verb_parses_with_and_without_an_id() {
        assert!(matches!(
            parse_line("/projects use 4f2a"),
            Parsed::Run(Verb::Projects(ProjectsArgs {
                action: ProjectsCommand::Use(ProjectsUseArgs { ref id, clear: false, .. })
            })) if id.as_deref() == Some("4f2a")
        ));
        assert!(matches!(
            parse_line("/projects use --clear"),
            Parsed::Run(Verb::Projects(ProjectsArgs {
                action: ProjectsCommand::Use(ProjectsUseArgs { clear: true, .. })
            }))
        ));
        // Bare `use` asks which project this machine is filing under.
        assert!(matches!(
            parse_line("/projects use"),
            Parsed::Run(Verb::Projects(ProjectsArgs {
                action: ProjectsCommand::Use(ProjectsUseArgs { ref id, clear: false, .. })
            })) if id.is_none()
        ));
    }

    #[test]
    fn creating_a_project_carries_its_visibility_through() {
        let Parsed::Run(Verb::Projects(ProjectsArgs {
            action: ProjectsCommand::Create(create),
        })) = parse_line("/projects create acme --visibility restricted")
        else {
            panic!("expected a create verb");
        };
        assert_eq!(create.name, "acme");
        assert_eq!(create.visibility.as_deref(), Some("restricted"));
    }

    /// The page prompts accept spaces. Taking only the first token silently
    /// created or renamed things to the first word, so every name-shaped
    /// argument joins the rest of the line.
    #[test]
    fn multi_word_names_survive_the_slash_parser() {
        let Parsed::Run(Verb::Projects(ProjectsArgs {
            action: ProjectsCommand::Create(create),
        })) = parse_line("/projects create Amruth Jakku's project")
        else {
            panic!("expected a create verb");
        };
        assert_eq!(create.name, "Amruth Jakku's project");

        let Parsed::Run(Verb::Projects(ProjectsArgs {
            action: ProjectsCommand::Rename(rename),
        })) = parse_line("/projects rename pr-1 Payments API")
        else {
            panic!("expected a rename verb");
        };
        assert_eq!(rename.id, "pr-1");
        assert_eq!(rename.name, "Payments API");

        let Parsed::Run(Verb::Teams(TeamsArgs {
            action: TeamsCommand::Create(team),
        })) = parse_line("/teams create Platform Team")
        else {
            panic!("expected a team create verb");
        };
        assert_eq!(team.name, "Platform Team");

        let Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::Rename(org),
        })) = parse_line("/org rename Memnoth Labs")
        else {
            panic!("expected an org rename verb");
        };
        assert_eq!(org.name, "Memnoth Labs");
    }

    #[test]
    fn destructive_cloud_commands_need_the_flag_the_session_can_read() {
        // The confirmation prompt reads stdin, which the session owns; the flag is
        // how a person answers it here.
        assert!(matches!(
            parse_line("/projects delete abc"),
            Parsed::Usage(ref message) if message.contains("--yes")
        ));
        assert!(matches!(
            parse_line("/projects delete abc --yes"),
            Parsed::Run(Verb::Projects(ProjectsArgs {
                action: ProjectsCommand::Delete(_)
            }))
        ));
        assert!(matches!(
            parse_line("/keys revoke-all"),
            Parsed::Usage(ref message) if message.contains("--yes")
        ));
        assert!(matches!(
            parse_line("/keys revoke-all --yes"),
            Parsed::Run(Verb::Keys(KeysArgs {
                action: KeysCommand::RevokeAll(_)
            }))
        ));
    }

    #[test]
    fn commands_that_print_a_secret_once_open_a_form_rather_than_a_transcript_line() {
        // The session persists every answer into its transcript, so these two
        // are the only cloud commands that do not answer in it: they open a
        // screen whose result is shown once and never written down.
        assert!(matches!(
            parse_line("/keys create --name laptop"),
            Parsed::KeyCreate {
                name: Some(ref name),
                scope: None,
                project: None,
                expires_in_days: None,
                never_expires: false,
            } if name == "laptop"
        ));
        assert!(matches!(
            parse_line("/org invite bob@example.com"),
            Parsed::Invite {
                email: Some(ref email),
                role: None,
            } if email == "bob@example.com"
        ));
        // A bare command opens the same form, empty.
        assert!(matches!(
            parse_line("/keys create"),
            Parsed::KeyCreate { name: None, .. }
        ));
        assert!(matches!(
            parse_line("/org invite"),
            Parsed::Invite { email: None, .. }
        ));
        // An expiry that is not a number is refused before a form opens, not
        // silently dropped inside it.
        assert!(matches!(
            parse_line("/keys create --expires-in-days soon"),
            Parsed::Unknown(ref message) if message.contains("--expires-in-days")
        ));
        assert!(matches!(
            parse_line("/keys create --never-expires"),
            Parsed::KeyCreate {
                never_expires: true,
                expires_in_days: None,
                ..
            }
        ));
        assert!(matches!(
            parse_line("/keys create --never-expires --expires-in-days 30"),
            Parsed::Unknown(ref message) if message.contains("cannot be combined")
        ));
        // The read-only siblings stay reachable.
        assert!(matches!(
            parse_line("/org invites"),
            Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::Invites(_)
            }))
        ));
    }

    #[test]
    fn an_empty_combined_search_says_what_to_do_next() {
        let answer = combined_search_answer(
            &Ok(serde_json::json!({"count": 0})),
            &Ok(serde_json::json!({"count": 0})),
        );
        assert!(answer.contains("kg index"));
        assert!(answer.contains("vault remember"));
    }

    fn mention_workspace() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp workspace");
        for path in ["src/lib.rs", "src/tui/app.rs", "docs/readme.md"] {
            let full = dir.path().join(path);
            std::fs::create_dir_all(full.parent().expect("parent")).expect("mkdir");
            std::fs::write(&full, "fn main() {}").expect("write fixture");
        }
        dir
    }

    fn open_at(app: &mut App, text: &str, root: &Path) {
        // The composer calls `sync_slash` after every character: that is the
        // real "typing @" opens the picker" path, not a test-only entry point.
        app.completion.workspace_root = root.to_path_buf();
        app.input = text.to_string();
        app.cursor = text.chars().count();
        app.sync_slash();
    }

    #[test]
    fn at_opens_all_three_groups_with_real_or_empty_rows() {
        let dir = mention_workspace();
        let mut app = App::new("s", false);
        open_at(&mut app, "@", dir.path());

        assert!(app.mentions.is_open(), "a bare @ opens the picker");
        for kind in [MentionKind::Skill, MentionKind::Agent, MentionKind::File] {
            assert!(
                app.mentions.rows.iter().any(|row| row.kind == kind),
                "{kind:?} must have a row or a truthful empty line: {:?}",
                app.mentions.rows
            );
        }
        assert!(
            app.mentions
                .rows
                .iter()
                .any(|row| row.kind == MentionKind::File && row.enabled),
            "the fixture workspace has files"
        );
        // Skills and agents are never invented: every real row must name a
        // skill from the registry or a compiled-in agent role.
        let skill_names = memnoth_skills::commands::skill_names();
        for row in app
            .mentions
            .rows
            .iter()
            .filter(|row| row.kind == MentionKind::Skill && row.enabled)
        {
            let name = row.name.strip_prefix("@skill:").expect("skill token");
            assert!(
                skill_names.iter().any(|real| real == name),
                "invented skill {name}"
            );
        }
        let roles: Vec<String> = memnoth_agent::builtin::builtin_specs()
            .into_iter()
            .map(|spec| spec.name)
            .collect();
        for row in app
            .mentions
            .rows
            .iter()
            .filter(|row| row.kind == MentionKind::Agent && row.enabled)
        {
            let name = row.name.strip_prefix("@agent:").expect("agent token");
            assert!(
                roles.iter().any(|real| real == name),
                "invented agent {name}"
            );
        }
        // A category with nothing to offer says so instead of shipping a fake.
        if skill_names.is_empty() {
            assert!(
                app.mentions
                    .rows
                    .iter()
                    .any(|row| !row.enabled && row.name.contains("no skills"))
            );
        }
    }

    #[test]
    fn a_query_filters_across_all_groups() {
        let dir = mention_workspace();
        let mut app = App::new("s", false);
        open_at(&mut app, "@lib", dir.path());

        assert!(app.mentions.is_open());
        for row in app.mentions.rows.iter().filter(|row| row.enabled) {
            assert!(
                fuzzy_hits("lib", row.name.strip_prefix('@').unwrap_or(&row.name)).is_some(),
                "{:?} does not match the query",
                row.name
            );
        }
        assert!(
            app.mentions
                .rows
                .iter()
                .any(|row| row.kind == MentionKind::File && row.enabled),
            "src/lib.rs matches"
        );
    }

    #[test]
    fn an_empty_category_says_so_instead_of_inventing_an_entry() {
        let dir = mention_workspace();
        let mut app = App::new("s", false);
        open_at(&mut app, "@zzqz", dir.path());

        for kind in [MentionKind::Skill, MentionKind::Agent, MentionKind::File] {
            let rows: Vec<&MentionRow> = app
                .mentions
                .rows
                .iter()
                .filter(|row| row.kind == kind)
                .collect();
            assert!(!rows.is_empty(), "{kind:?} has a row");
            assert!(
                rows.iter().all(|row| !row.enabled),
                "{kind:?} has no invented match: {rows:?}"
            );
            assert!(
                rows.iter().any(|row| row.name.starts_with("no ")),
                "{kind:?} explains the miss: {rows:?}"
            );
        }
        assert!(app.mentions.selectable_rows().is_empty());
    }

    #[test]
    fn a_path_like_query_puts_files_first() {
        let dir = mention_workspace();
        let mut app = App::new("s", false);
        open_at(&mut app, "@src/", dir.path());

        let first = app
            .mentions
            .rows
            .iter()
            .find(|row| row.enabled)
            .expect("a selectable row");
        assert_eq!(
            first.kind,
            MentionKind::File,
            "files win for path-like queries"
        );
        assert!(
            first.name.replace('\\', "/").starts_with("@src/"),
            "unexpected file row: {:?}",
            first.name
        );
        assert_eq!(app.mentions.selected_index(), 0);
    }

    #[test]
    fn tab_cycles_without_editing_the_line() {
        let dir = mention_workspace();
        let mut app = App::new("s", false);
        open_at(&mut app, "@", dir.path());
        let before = app.input.clone();
        let first = app.mentions.selected_index();
        let count = app.mentions.selectable_rows().len();

        app.complete_path(dir.path());
        assert_ne!(app.mentions.selected_index(), first);
        assert_eq!(app.input, before, "a completion key never edits the prompt");
        for _ in 1..count {
            app.complete_path(dir.path());
        }
        assert_eq!(app.mentions.selected_index(), first, "cycling wraps");
    }

    #[test]
    fn enter_inserts_the_token_and_keeps_both_sides_of_the_line() {
        let dir = mention_workspace();
        let mut app = App::new("s", false);
        app.completion.workspace_root = dir.path().to_path_buf();
        app.input = "tell @rev about it".to_string();
        app.cursor = "tell @rev".chars().count(); // just past the mention
        app.sync_slash();
        assert!(app.mentions.is_open(), "the mention ends at the cursor");
        let agent = app
            .mentions
            .rows
            .iter()
            .position(|row| row.enabled && row.kind == MentionKind::Agent)
            .expect("a built-in agent role");
        app.mentions.selected = agent;
        let token = app.mentions.rows[agent].token.clone();

        // The composer sets `pending_submit` on Enter; the run loop then takes
        // the line, which is where an open picker redirects the key.
        assert!(
            app.take_input().is_empty(),
            "a mention is not sent as a turn"
        );
        assert_eq!(app.input, format!("tell {token} about it"));
        assert_eq!(app.cursor, "tell ".chars().count() + token.chars().count());
        assert_eq!(app.input.matches('@').count(), 1, "no duplicate @");
        assert!(!app.mentions.is_open(), "the picker closes after insertion");
    }

    #[test]
    fn esc_closes_the_picker_without_leaving_a_stale_token() {
        let dir = mention_workspace();
        let mut app = App::new("s", false);
        open_at(&mut app, "@src", dir.path());
        assert!(app.mentions.is_open());
        // This is the composer's Esc sequence: cancel, then the cleared line
        // is re-synced. `cancel_completion` alone must not eat the highlight,
        // because the same call precedes Up/Down.
        app.cancel_completion();
        assert!(
            app.mentions.is_open(),
            "the arrow keys still own the picker"
        );
        app.input.clear();
        app.cursor = 0;
        app.sync_slash();
        assert!(!app.mentions.is_open());
    }

    /// A long transcript makes the off-by-one visible: following must end on
    /// the last visual row, and work that arrives while someone is reading
    /// history must leave their offset alone.
    #[test]
    fn following_pins_exactly_and_new_work_never_yanks_a_reader() {
        let mut app = App::new("s", false);
        for index in 0..40 {
            app.push(EntryRole::Answer, format!("answer line {index:02}"));
        }
        app.set_viewport(50, 6);
        app.to_bottom();
        app.clamp_scroll();
        let max = app.max_scroll();
        assert_eq!(app.scroll, max, "follow must sit on the exact last page");
        assert_eq!(
            app.scroll + app.view_height,
            app.visual_rows_cached(app.view_width).len(),
            "the newest visual line must be inside the viewport"
        );

        // New work while following keeps the pin, at the new exact max.
        app.push_tool("read something".to_string());
        app.append_stream_delta("a new answer");
        app.clamp_scroll();
        assert_eq!(app.scroll, app.max_scroll());

        // A reader who scrolled up keeps their absolute line through the same
        // work. Only their own next turn is an explicit request to look down.
        app.page_up();
        let held = app.scroll;
        assert!(!app.follow);
        app.push_tool("another read".to_string());
        app.append_stream_delta("more words");
        app.set_follow_ups(None, vec![]);
        app.clamp_scroll();
        assert!(!app.follow, "agent work must not re-enable following");
        assert_eq!(app.scroll, held, "the reader's position did not move");
        app.push(EntryRole::User, "my next question");
        assert!(app.follow, "the person's own turn snaps to the newest line");
    }

    #[test]
    fn page_and_home_end_move_by_the_viewport_with_no_off_by_one() {
        let mut app = App::new("s", false);
        for index in 0..30 {
            app.push(EntryRole::Answer, format!("line {index:02}"));
        }
        app.set_viewport(40, 5);
        app.clamp_scroll();
        let max = app.max_scroll();
        assert!(max >= 10, "the fixture must actually overflow");

        app.page_up();
        assert_eq!(app.scroll, max.saturating_sub(5));
        app.page_up();
        app.page_up();
        app.page_up();
        app.page_up();
        assert_eq!(app.scroll, 0, "PgUp clamps at the top, not below it");
        assert!(!app.follow);

        app.page_down();
        assert_eq!(app.scroll, 5, "PgDn moves exactly one viewport");
        app.page_down();
        app.page_down();
        app.page_down();
        app.page_down();
        app.page_down();
        assert_eq!(app.scroll, max, "PgDn lands on the exact last page");
        assert!(app.follow, "reaching the end resumes following");

        app.to_top();
        assert_eq!(app.scroll, 0);
        assert!(!app.follow);
        app.to_bottom();
        assert_eq!(app.scroll, app.max_scroll());
        assert!(app.follow);

        // A transcript shorter than the viewport has a single valid offset.
        let mut short = App::new("s", false);
        short.push(EntryRole::Answer, "one line");
        short.set_viewport(80, 20);
        short.page_down();
        short.clamp_scroll();
        assert_eq!(short.max_scroll(), 0);
        assert_eq!(short.scroll, 0);
    }

    #[test]
    fn a_resize_clamps_the_offset_without_losing_the_reading_position() {
        let mut app = App::new("s", false);
        for index in 0..60 {
            app.push(EntryRole::Answer, format!("a long answer line {index:02}"));
        }
        app.set_viewport(40, 5);
        app.clamp_scroll();
        app.page_up();
        let held = app.scroll;
        assert!(!app.follow);

        // A shorter viewport grows the max: the same line stays on screen.
        app.set_viewport(40, 3);
        app.clamp_scroll();
        assert_eq!(app.scroll, held.min(app.max_scroll()));
        assert!(!app.follow);

        // A taller viewport can swallow the whole transcript. The offset is
        // clamped to zero and the reader is not silently flipped to following.
        app.set_viewport(40, 500);
        app.clamp_scroll();
        assert_eq!(app.max_scroll(), 0);
        assert_eq!(app.scroll, 0);
        assert!(!app.follow);
    }

    #[test]
    fn padding_rows_are_real_visual_lines_in_the_scroll_math() {
        let mut app = App::new("s", false);
        app.push(
            EntryRole::Answer,
            "a first turn so the card is not row zero",
        );
        app.push(EntryRole::User, "a question with an answer");
        app.push(EntryRole::Answer, "an answer");
        app.entries[2].stats = Some("17s · 3 tools · 6 tok/s".to_string());
        app.touch_visual();
        app.set_viewport(40, 4);

        let rows = app.visual_rows_cached(40);
        let padding = rows
            .iter()
            .filter(|(_, _, _, _, entry, _)| entry.is_none())
            .count();
        // Ending air + both card pads + the gap after the card + the answer's
        // air row and pace row. All six are drawn and all six count towards
        // `max_scroll`.
        assert_eq!(padding, 6, "every added row is a visual line: {rows:?}");
        assert_eq!(app.max_scroll(), rows.len().saturating_sub(4));
    }

    #[test]
    fn wrapped_rows_are_cached_and_invalidated_on_every_content_change() {
        let mut app = App::new("s", false);
        app.push(EntryRole::Answer, "a line long enough to wrap when narrow");
        let first = app.visual_rows_cached(80);
        let same = app.visual_rows_cached(80);
        assert!(
            std::rc::Rc::ptr_eq(&first, &same),
            "an idle frame reuses the wrapped rows"
        );

        // A width change is part of the key.
        let narrow = app.visual_rows_cached(20);
        assert!(!std::rc::Rc::ptr_eq(&same, &narrow));
        assert!(
            narrow.len() > same.len(),
            "narrower text wraps to more rows"
        );
        assert!(
            std::rc::Rc::ptr_eq(&narrow, &app.visual_rows_cached(20)),
            "the new width is cached too"
        );

        // An explicit invalidation, a new turn and a format change all rebuild.
        app.touch_visual();
        assert!(!std::rc::Rc::ptr_eq(&narrow, &app.visual_rows_cached(20)));
        app.push(EntryRole::Answer, "another line");
        let grown = app.visual_rows_cached(80);
        assert!(!std::rc::Rc::ptr_eq(&first, &grown));
        app.set_thinking(ThinkingView::Always);
        assert!(!std::rc::Rc::ptr_eq(&grown, &app.visual_rows_cached(80)));
        assert!(
            app.visual_rows_cached(80)
                .last()
                .is_some_and(|row| row.1.width() > 0),
            "the rebuilt rows still render the transcript"
        );
    }

    #[test]
    fn tool_cards_setting_persists_like_the_other_ui_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new("s", false);
        app.config_path = dir.path().join("config.toml");
        assert!(
            app.tool_cards,
            "cards are on until the config says otherwise"
        );
        assert!(app.set_tool_cards(false), "an ordinary config saves");
        assert!(!app.tool_cards);
        let saved = crate::Config::load(&app.config_path).expect("tool_cards must be saved");
        assert_eq!(
            saved.ui.and_then(|ui| ui.tool_cards),
            Some(false),
            "the next launch reads [ui] tool_cards"
        );
    }

    #[test]
    fn a_finished_edit_call_carries_its_card_from_the_arguments() {
        let mut app = App::new("s", false);
        app.start_tool_call("c1", "edit_file");
        app.append_tool_input(
            "c1",
            r#"{"path":"src/a.rs","old":"let x = 1;","new":"let x = 2;"}"#,
        );
        app.finish_tool_call("c1", "edited src/a.rs (1 lines → 1)", None);
        let entry = &app.entries[0];
        assert_eq!(entry.role, EntryRole::ToolDone);
        assert_eq!(
            entry.card,
            Some(ToolCard::Edit {
                path: "src/a.rs".to_string(),
                old: "let x = 1;".to_string(),
                new: "let x = 2;".to_string(),
                at_ms: entry.at_ms,
            })
        );
        assert!(
            app.expanded_tools.contains(&0),
            "an edit opens its full diff by default; o folds it"
        );
        assert!(
            app.entries[0].group_expanded,
            "the Work group holding an edit opens by default"
        );
    }

    #[test]
    fn an_edit_with_empty_old_is_a_creation_card_not_a_claim() {
        let mut app = App::new("s", false);
        app.start_tool_call("c1", "edit_file");
        app.append_tool_input(
            "c1",
            r#"{"path":"src/new.rs","old":"","new":"fn main() {}"}"#,
        );
        app.finish_tool_call("c1", "created src/new.rs (1 lines)", None);
        assert!(matches!(app.entries[0].card, Some(ToolCard::Write { .. })));
    }

    #[test]
    fn write_file_becomes_a_code_card_with_create_or_replace_wording() {
        let mut app = App::new("s", false);
        app.start_tool_call("c1", "write_file");
        app.append_tool_input(
            "c1",
            r#"{"path":"car2.html","content":"<!DOCTYPE html>\n<html></html>\n"}"#,
        );
        assert_eq!(app.entries[0].text, "Write car2.html");
        app.finish_tool_call(
            "c1",
            "created car2.html (2 lines). The code graph is stale",
            None,
        );
        match &app.entries[0].card {
            Some(ToolCard::Write {
                path,
                new,
                replaced,
            }) => {
                assert_eq!(path, "car2.html");
                assert!(new.contains("<!DOCTYPE html>"));
                assert!(!replaced, "created is not a replacement");
            }
            other => panic!("expected a write card, got {other:?}"),
        }
        app.toggle_detail(0);
        let rendered = visual_texts(&app, 90).join("\n");
        assert!(rendered.contains("create car2.html"), "{rendered}");
        assert!(rendered.contains("1 + <!DOCTYPE html>"), "{rendered}");

        app.start_tool_call("c2", "write_file");
        app.append_tool_input("c2", r#"{"path":"car2.html","content":"<html></html>"}"#);
        app.finish_tool_call("c2", "edited car2.html (1 lines)", None);
        match &app.entries[1].card {
            Some(ToolCard::Write { replaced, .. }) => assert!(replaced),
            other => panic!("expected a replaced write card, got {other:?}"),
        }
    }

    #[test]
    fn a_shell_card_learns_its_tail_outcome_and_pace_at_finish() {
        let mut app = App::new("s", false);
        app.start_tool_call("c1", "run_command");
        app.append_tool_input("c1", r#"{"command":"cargo test"}"#);
        let output: String = (0..12).map(|i| format!("line {i}\n")).collect::<String>();
        app.finish_tool_call("c1", &output, None);
        match &app.entries[0].card {
            Some(ToolCard::Shell {
                cmd,
                tail,
                ok,
                secs,
            }) => {
                assert_eq!(cmd, "cargo test");
                assert_eq!(tail.lines().count(), 8);
                assert!(tail.contains("line 11") && !tail.contains("line 0\n"));
                assert!(*ok);
                assert!(secs.is_some_and(|secs| secs >= 0.0));
            }
            other => panic!("expected a shell card, got {other:?}"),
        }
        assert!(
            !app.expanded_tools.contains(&0),
            "a passing run starts folded"
        );

        app.start_tool_call("c2", "run_command");
        app.append_tool_input("c2", r#"{"command":"cargo test"}"#);
        app.finish_tool_call("c2", "", Some("exit 101"));
        assert!(
            app.expanded_tools.contains(&1),
            "a failed run starts opened so its tail is on screen"
        );
    }

    #[test]
    fn the_newest_card_toggle_and_edit_fold_scrub_only_answer_once() {
        let mut app = App::new("s", false);
        assert!(!app.toggle_latest_tool_card());
        assert!(!app.adjust_latest_edit_fold(-0.1));

        app.start_tool_call("c1", "edit_file");
        app.append_tool_input("c1", r#"{"path":"a.rs","old":"x","new":"y"}"#);
        app.finish_tool_call("c1", "edited a.rs", None);
        assert!(app.expanded_tools.contains(&0), "an edit starts expanded");
        assert!(app.toggle_latest_tool_card());
        assert!(!app.expanded_tools.contains(&0), "o folds it back");
        assert!(app.toggle_latest_tool_card());
        assert!(app.expanded_tools.contains(&0), "o opens it again");
        assert!(app.adjust_latest_edit_fold(-0.25));
        assert_eq!(app.fold_pos.get(&0), Some(&0.75));
        assert!(app.adjust_latest_edit_fold(-5.0));
        assert_eq!(app.fold_pos.get(&0), Some(&0.0), "the fold clamps");
    }

    #[test]
    fn finished_cards_render_in_place_of_the_run_fold_and_group_reads() {
        let mut app = App::new("s", false);
        app.start_tool_call("r1", "read_file");
        app.append_tool_input("r1", r#"{"path":"a.rs","start":1,"end":9}"#);
        app.finish_tool_call("r1", "raw", None);
        app.start_tool_call("r2", "read_file");
        app.append_tool_input("r2", r#"{"path":"b.rs"}"#);
        app.finish_tool_call("r2", "raw", None);
        app.start_tool_call("e1", "edit_file");
        app.append_tool_input("e1", r#"{"path":"a.rs","old":"x","new":"y"}"#);
        app.finish_tool_call("e1", "edited a.rs", None);

        let body: Vec<String> = app
            .visual_lines(80)
            .iter()
            .map(|(_, line, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect();
        let joined = body.join("\n");
        assert!(
            joined.contains("Work · 3 steps · 2 reads · 1 edit"),
            "a turn carries one Work summary: {joined}"
        );
        assert!(
            joined.contains("Exhibit A — a.rs:1-9"),
            "an edit opens the Work group by default: {joined}"
        );
        assert!(
            joined.contains("Exhibit B — b.rs") && joined.contains("edit a.rs"),
            "the edit is visible without a click: {joined}"
        );
        assert!(
            joined.contains("1 - x") && joined.contains("1 + y"),
            "the edit card renders expanded by default: {joined}"
        );

        app.toggle_work_group(0);
        assert!(
            !app.entries[0].group_expanded,
            "the open Work summary toggles the group"
        );
        let folded: Vec<String> = app
            .visual_lines(80)
            .iter()
            .map(|(_, line, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect();
        let folded = folded.join("\n");
        assert!(
            folded.contains("Work · 3 steps"),
            "the Work summary still stands: {folded}"
        );
        assert!(
            !folded.contains("Exhibit A") && !folded.contains("edit a.rs"),
            "the group folds as one: {folded}"
        );

        // A second edit in the same turn must not override the manual fold.
        app.start_tool_call("e2", "edit_file");
        app.append_tool_input("e2", r#"{"path":"a.rs","old":"z","new":"w"}"#);
        app.finish_tool_call("e2", "edited a.rs", None);
        assert!(
            !app.entries[0].group_expanded,
            "the explicit collapse still wins over the edit-open default"
        );

        // With cards off, the opened group falls back to plain text rows.
        app.toggle_work_group(0);
        app.set_tool_cards(false);
        let text_only: Vec<String> = app
            .visual_lines(80)
            .iter()
            .map(|(_, line, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect();
        assert!(
            text_only.join("\n").contains("steps"),
            "the Work summary still stands"
        );
    }

    fn visual_texts(app: &App, width: usize) -> Vec<String> {
        app.visual_lines(width)
            .iter()
            .map(|(_, line, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn interleaved_reasoning_and_tools_fold_by_turn_phase() {
        let mut app = App::new("s", false);
        app.push(EntryRole::User, "whats the codebase about?");
        app.append_reasoning_delta("First thought about the workspace layout and files.");
        app.finish_reasoning();
        app.start_tool_call("c1", "read_file");
        app.append_tool_input("c1", r#"{"path":"package.json"}"#);
        app.finish_tool_call("c1", "ok", None);
        app.append_reasoning_delta("Second thought after the read.");
        app.finish_reasoning();
        app.start_tool_call("c2", "run_command");
        app.append_tool_input("c2", r#"{"command":"dir"}"#);
        app.finish_tool_call("c2", "files", None);
        app.push(EntryRole::Answer, "This is the workspace.");

        let rows = visual_texts(&app, 96);
        let joined = rows.join("\n");
        let thinking: Vec<&String> = rows
            .iter()
            .filter(|row| row.contains("Thought for"))
            .collect();
        assert_eq!(
            thinking.len(),
            1,
            "one reasoning summary per turn: {joined}"
        );
        assert!(thinking[0].contains("2 phases"), "{}", thinking[0]);
        let work: Vec<&String> = rows.iter().filter(|row| row.contains("Work ·")).collect();
        assert_eq!(work.len(), 1, "one work summary per turn: {joined}");
        assert!(work[0].contains("2 steps"), "{}", work[0]);
        assert!(
            !joined.contains("First thought") && !joined.contains("Exhibit A"),
            "collapsed summaries hide bodies and cards: {joined}"
        );
        let answer = rows
            .iter()
            .position(|row| row.contains("This is the workspace."))
            .expect("answer row");
        assert!(
            rows[answer - 1].trim().is_empty(),
            "one blank row separates the activity stack from the answer: {joined}"
        );

        app.toggle_thinking();
        let opened = visual_texts(&app, 96).join("\n");
        assert!(opened.contains("First thought"), "{opened}");
        assert!(opened.contains("Second thought"), "{opened}");
        app.toggle_thinking();
        assert!(app.toggle_detail(2), "the Work summary opens the group");
        let opened = visual_texts(&app, 96).join("\n");
        assert!(opened.contains("Exhibit A — package.json"), "{opened}");
        assert!(opened.contains("ran dir"), "{opened}");
    }

    #[test]
    fn focus_combines_activity_and_verbose_opens_groups() {
        let mut app = App::new("s", false);
        app.push(EntryRole::User, "what is here?");
        app.append_reasoning_delta("Looking around the workspace first.");
        app.finish_reasoning();
        app.start_tool_call("c1", "read_file");
        app.append_tool_input("c1", r#"{"path":"README.md"}"#);
        app.finish_tool_call("c1", "ok", None);
        app.push(EntryRole::Answer, "A README.");

        app.detail_mode = DetailMode::Focus;
        let focus = visual_texts(&app, 96).join("\n");
        assert!(focus.contains("Work · 1 step"), "{focus}");
        assert!(focus.contains("1 thought"), "{focus}");
        assert!(!focus.contains("Thought for"), "{focus}");
        assert!(!focus.contains("Exhibit A"), "{focus}");

        app.detail_mode = DetailMode::Verbose;
        let verbose = visual_texts(&app, 96).join("\n");
        assert!(verbose.contains("Thought for"), "{verbose}");
        assert!(verbose.contains("Exhibit A — README.md"), "{verbose}");
        assert!(verbose.contains("Looking around"), "{verbose}");
    }

    #[test]
    fn dossier_lines_name_only_real_turn_facts() {
        let mut app = App::new("s", false);
        assert_eq!(app.dossier_lines(40), vec!["no turn yet".to_string()]);
        app.push(EntryRole::User, "fix it");
        app.append_reasoning_delta("Inspecting the file and running a check.");
        app.finish_reasoning();
        app.start_tool_call("c1", "read_file");
        app.append_tool_input("c1", r#"{"path":"src/lib.rs","start":1,"end":3}"#);
        app.finish_tool_call("c1", "ok", None);
        app.start_tool_call("c2", "edit_file");
        app.append_tool_input(
            "c2",
            r#"{"path":"src/lib.rs","old":"one","new":"two\nthree"}"#,
        );
        app.finish_tool_call("c2", "edited src/lib.rs", None);
        app.start_tool_call("c3", "run_command");
        app.append_tool_input("c3", r#"{"command":"cargo test"}"#);
        app.finish_tool_call("c3", "ok", None);
        app.push(EntryRole::Answer, "Done.");
        app.context_window_used = Some(40_000);
        app.context_window_size = Some(100_000);

        let joined = app.dossier_lines(80).join("\n");
        assert!(joined.contains("Turn · settled"), "{joined}");
        assert!(joined.contains("Work · 3 steps"), "{joined}");
        assert!(joined.contains("Files · 1 changed"), "{joined}");
        assert!(joined.contains("src/lib.rs +2 -1"), "{joined}");
        assert!(joined.contains("Checks · 1 passed"), "{joined}");
        assert!(joined.contains("Context · 40% · 40.0k/100.0k"), "{joined}");
        assert!(
            !joined.contains("Beliefs · 0"),
            "an absent section is omitted, not rendered as a zero: {joined}"
        );
    }

    #[test]
    fn detail_and_dossier_preferences_persist_and_parse() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new("s", false);
        app.config_path = dir.path().join("config.toml");
        assert!(app.set_detail_mode(DetailMode::Focus));
        assert!(app.set_dossier(true));
        let saved = crate::Config::load(&app.config_path).expect("preferences saved");
        let ui = saved.ui.expect("[ui] table");
        assert_eq!(ui.detail.as_deref(), Some("focus"));
        assert_eq!(ui.dossier, Some(true));

        assert!(matches!(
            parse_line("/focus"),
            Parsed::Detail(Some(DetailMode::Focus))
        ));
        assert!(matches!(
            parse_line("/detail calm"),
            Parsed::Detail(Some(DetailMode::Calm))
        ));
        assert!(matches!(parse_line("/dossier"), Parsed::Dossier(None)));
        assert!(matches!(
            parse_line("/dossier off"),
            Parsed::Dossier(Some(false))
        ));
    }

    #[test]
    fn transcript_pager_includes_folded_bodies_and_details() {
        let mut app = App::new("s", false);
        app.push(EntryRole::User, "inspect");
        app.append_reasoning_delta("A private reasoning body.");
        app.finish_reasoning();
        app.start_tool_call("c1", "read_file");
        app.append_tool_input("c1", r#"{"path":"src/lib.rs"}"#);
        app.finish_tool_call("c1", "file contents here", None);
        app.push(EntryRole::Answer, "The answer.");
        let joined = app.transcript_pager_lines().join("\n");
        assert!(joined.contains("› inspect"), "{joined}");
        assert!(joined.contains("A private reasoning body."), "{joined}");
        assert!(joined.contains("file contents here"), "{joined}");
        assert!(joined.contains("◆ The answer."), "{joined}");
    }

    #[test]
    fn a_drag_holds_its_passage_through_a_repeat() {
        let mut app = App::new("s", false);
        app.push(EntryRole::Answer, "alpha on the first long line of text");
        app.push(EntryRole::Answer, "omega on the second long line of text");
        app.set_viewport(20, 6);
        app.clamp_scroll();
        let rows = app.visual_rows_cached(20);
        let first = rows
            .iter()
            .position(|(_, line, _, _, _, _)| {
                line.spans.iter().any(|span| span.content.contains("alpha"))
            })
            .expect("alpha is drawn");
        let last = rows
            .iter()
            .position(|(_, line, _, _, _, _)| {
                line.spans.iter().any(|span| span.content.contains("omega"))
            })
            .expect("omega is drawn");
        app.begin_selection(first);
        app.extend_selection(last);
        let key = app.selection_key;

        // Re-wrapping at a different width changes the visual indices, but the
        // selection is keyed to the same content.
        app.set_viewport(45, 6);
        let rows = app.visual_rows_cached(45);
        app.sync_selection(&rows);
        assert_eq!(app.selection_key, key, "the anchor is content, not a row");
        let (start, end) = app.selection.expect("the drag is still active");
        let selected: String = rows[start..=end]
            .iter()
            .map(|(_, line, _, _, _, _)| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect();
        assert!(selected.contains("alpha") && selected.contains("omega"));
    }

    #[test]
    fn pointer_rows_map_through_the_transcript_origin() {
        let mut app = App::new("s", false);
        for index in 0..20 {
            app.push(EntryRole::Answer, format!("line {index:02}"));
        }
        app.set_viewport(40, 5);
        app.set_transcript_origin(1);
        app.scroll = 3;
        assert_eq!(app.visual_line_at_pointer(0), None, "above the transcript");
        assert_eq!(app.visual_line_at_pointer(1), Some(3));
        assert_eq!(app.visual_line_at_pointer(5), Some(7));
        assert_eq!(
            app.visual_line_at_pointer(6),
            None,
            "below the visible viewport"
        );
    }

    #[test]
    fn compaction_card_shows_live_state_then_stats_summary_and_reveal_hint() {
        let mut app = App::new("s", false);
        let now = crate::session::now_ms();
        app.entries.push(Entry {
            role: EntryRole::Compaction,
            text: String::new(),
            at_ms: now,
            live: true,
            expanded: false,
            group_expanded: false,
            group_touched: false,
            agent_failed: false,
            agent_run_id: None,
            duration_ms: None,
            stats: None,
            turn_detail: None,
            tool_call_id: None,
            tool_detail: Some("summarizing 42 messages · keeping the last 2 exact".into()),
            tool_name: None,
            card: None,
            follow_ups: Vec::new(),
        });
        let live = visual_texts(&app, 96).join("\n");
        assert!(live.contains("Compacting ·"), "{live}");
        assert!(
            live.contains("summarizing 42 messages · keeping the last 2 exact"),
            "{live}"
        );
        assert!(app.animating() || !app.motion.enabled);

        let summary = "## Summary\n\n- fixed the redirect in `src/login.rs`\n- tests pass\n- line 4\n- line 5\n- line 6\n- line 7\n- line 8\n- line 9\n- line 10\n- line 11\n- line 12\n- line 13";
        let entry = app.entries.last_mut().unwrap();
        entry.live = false;
        entry.text = summary.to_string();
        entry.tool_detail = None;
        entry.stats = Some(compaction_stats(790_300, 3_100, false, false));
        entry.duration_ms = Some(1_200);
        entry.at_ms = now.saturating_sub(1_200);
        app.touch_visual();
        assert!(
            app.animating(),
            "fresh settle keeps the arrival pulse alive"
        );

        let visual = visual_texts(&app, 96).join("\n");
        assert!(
            visual.contains("Compaction · 790.3k in · 3.1k out"),
            "compaction header carries the two totals: {visual}"
        );
        assert!(visual.contains("fixed the redirect"), "{visual}");
        assert!(
            visual.contains("more lines · click or o to expand"),
            "{visual}"
        );
        let header = app
            .visual_lines(96)
            .iter()
            .find(|(role, _, header, _)| *role == EntryRole::Compaction && *header)
            .map(|(_, line, _, _)| line.to_string())
            .expect("compaction header");
        assert!(header.starts_with("Compaction ·"), "{header}");

        // `o` opens the newest compaction card when it is the newest card.
        assert!(app.toggle_latest_tool_card(), "o opens the compaction card");
        let opened = visual_texts(&app, 96).join("\n");
        assert!(
            !opened.contains("more lines · click or o to expand"),
            "{opened}"
        );
        assert!(
            opened.contains("line 13"),
            "the whole summary is visible: {opened}"
        );
        assert!(app.toggle_latest_tool_card());
        assert!(visual_texts(&app, 96).join("\n").contains("more lines"));
    }

    #[test]
    fn a_resumed_compacted_session_opens_as_a_compaction_card() {
        let mut app = App::new("s", false);
        let mut session = Session::new("m");
        session.push(
            Role::System,
            "Compacted summary of 12 messages:\n\n## Decisions\n\n- keep `src/a.rs` untouched"
                .to_string(),
        );
        session.push(Role::User, "what next?");
        session.push(Role::Assistant, "next is the test");
        app.seed(&session);
        let card = app
            .entries
            .iter()
            .find(|entry| entry.role == EntryRole::Compaction)
            .expect("summary row becomes a compaction card");
        assert_eq!(card.stats.as_deref(), Some("12 messages summarised"));
        assert!(card.text.starts_with("## Decisions"), "{}", card.text);
        assert!(!card.live);
        let visual = visual_texts(&app, 96).join("\n");
        assert!(
            visual.contains("Compaction · 12 messages summarised"),
            "{visual}"
        );
        assert!(
            visual.contains("keep `src/a.rs` untouched")
                || visual.contains("keep src/a.rs untouched"),
            "{visual}"
        );
    }

    #[test]
    fn compaction_stats_mark_estimates_with_a_tilde_and_agent_names_read_cleanly() {
        assert_eq!(
            compaction_stats(790_300, 3_100, false, false),
            "790.3k in · 3.1k out"
        );
        assert_eq!(
            compaction_stats(1_000, 400, true, false),
            "~1.0k in · 400 out"
        );
        assert_eq!(agent_display_name("general-purpose"), "General-purpose");
        assert_eq!(agent_display_name("explore"), "Explore");
        assert_eq!(agent_display_name(""), "Agent");
        assert_eq!(format_agent_duration(0), "0.1s");
        assert_eq!(format_agent_duration(4_200), "4.2s");
        assert_eq!(format_agent_duration(125_000), "2m 05s");
    }
}

#[cfg(test)]
mod update_parse_tests {
    use super::*;

    #[test]
    fn slash_update_parses_check_channel_version_and_no_verify() {
        let Parsed::Run(Verb::Update(args)) = parse_line("/update check") else {
            panic!("`/update check` must parse to an update verb");
        };
        assert!(args.check);

        let Parsed::Run(Verb::Update(args)) = parse_line("/update --version 0.2.0 --no-verify")
        else {
            panic!("`/update --version …` must parse to an update verb");
        };
        assert_eq!(args.version.as_deref(), Some("0.2.0"));
        assert!(args.no_verify);

        let Parsed::Run(Verb::Update(args)) = parse_line("/update --channel beta") else {
            panic!("`/update --channel beta` must parse to an update verb");
        };
        assert_eq!(args.channel.as_deref(), Some("beta"));
        assert!(!args.check);
    }
}

/// Every command in the registry must resolve through the session parser
/// when typed without arguments. A row that the session cannot run is a
/// defect: `mn docs`, completions, and the palette all describe a command
/// the user cannot reach.
#[test]
fn every_registry_command_without_arguments_resolves() {
    let registry = memnoth_command::build_p0_registry().build();
    for spec in registry.all() {
        // `/sessions` is the session picker now. The CLI verb `mn session`
        // still exists, but the TUI no longer offers a second, older surface.
        if spec.cli_path.first().map(String::as_str) == Some("session") {
            continue;
        }
        let command = format!("/{}", spec.cli_path.join(" "));
        assert!(
            !matches!(parse_line(&command), Parsed::Unknown(_)),
            "registry command {:?} (cli_path {:?}) is not reachable from the session",
            spec.id,
            spec.cli_path
        );
    }
}

#[test]
fn context_verify_and_exit_ramp_open_their_screens() {
    assert!(matches!(
        parse_line("/context-verify"),
        Parsed::ContextVerifyOverlay {
            path: None,
            turn: None
        }
    ));
    match parse_line("/context-verify sessions/one.jsonl --turn 2") {
        Parsed::ContextVerifyOverlay { path, turn } => {
            assert_eq!(path, Some(PathBuf::from("sessions/one.jsonl")));
            assert_eq!(turn, Some(2));
        }
        other => panic!("expected the context-verify screen, got {other:?}"),
    }
    assert!(matches!(
        parse_line("/context-verify one.jsonl --turn nope"),
        Parsed::Usage(ref message) if message.contains("--turn N")
    ));

    assert!(matches!(
        parse_line("/exit-ramp"),
        Parsed::ExitRampOverlay { path: None }
    ));
    match parse_line("/exit-ramp exports/graph.json") {
        Parsed::ExitRampOverlay { path } => {
            assert_eq!(path, Some(PathBuf::from("exports/graph.json")));
        }
        other => panic!("expected the exit-ramp screen, got {other:?}"),
    }
}

#[test]
fn the_terminal_pointer_names_the_missing_arguments() {
    let message = terminal_verb_message("context-verify");
    assert!(message.contains("needs <session>"), "{message}");
    assert!(
        message.contains("memnoth context-verify <session>"),
        "{message}"
    );
    let generic = terminal_verb_message("no-such-verb");
    assert!(
        generic.contains("could not be run from that line"),
        "{generic}"
    );
}

#[test]
fn tranche_verbs_run_through_the_clap_fallback() {
    // Flag-style verbs parse word by word, exactly as `mn` parses them.
    let Parsed::Run(Verb::TeamPack(args)) =
        parse_line("/team-pack build --name cohort --owner owner-1")
    else {
        panic!("`/team-pack build …` must parse to a runnable verb");
    };
    assert!(
        matches!(
            &args.action,
            crate::team_pack_verb::TeamPackAction::Build(build)
                if build.name == "cohort" && build.owner == "owner-1"
        ),
        "the typed flags must reach the team-pack verb unchanged: {:?}",
        args.action
    );

    // Bare, where the verb needs its subcommand, clap refuses the line: the
    // typed terminal pointer is the fallback, not `Unknown`.
    assert!(
        matches!(parse_line("/team-pack"), Parsed::TerminalVerb(_)),
        "a bare `/team-pack` has no subcommand to run"
    );
}

#[test]
fn import_actions_resolve_to_the_external_import_verb() {
    let Parsed::Run(Verb::Import(args)) = parse_line("/import supermemory probe") else {
        panic!("/import supermemory probe must run the import verb");
    };
    let Some(ImportSourceCommand::External(source)) = &args.source else {
        panic!("the import verb must carry the external source");
    };
    assert!(matches!(
        source.action,
        Some(ExternalImportAction::Probe(_))
    ));

    let Parsed::Run(Verb::Import(args)) =
        parse_line("/import supermemory --from-file source.json apply --api-base http://local")
    else {
        panic!("/import supermemory ... apply must run the import verb");
    };
    let Some(ImportSourceCommand::External(source)) = &args.source else {
        panic!("the import verb must carry the external source");
    };
    assert_eq!(
        source.shared.from_file.as_deref(),
        Some(Path::new("source.json"))
    );
    match &source.action {
        Some(ExternalImportAction::Apply(options)) => {
            assert_eq!(options.api_base.as_deref(), Some("http://local"));
        }
        other => panic!("expected the apply action, got {other:?}"),
    }
}
