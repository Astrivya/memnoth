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
