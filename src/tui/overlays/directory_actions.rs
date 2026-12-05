//! The command menu shared by `/projects`, `/teams` and `/org`.
//!
//! Each directory lists what the org has. The verbs that *change* or inspect
//! the org live in the CLI, and used to be reachable only by remembering the
//! exact syntax. This module is the one registry of those verbs for the TUI:
//! the menu renders it, the help text reads it, and a coverage test fails when
//! a new `clap` subcommand is added without a row here.
//!
//! Running an action writes the equivalent slash line into the composer and
//! submits it, so there is exactly one implementation of every operation: the
//! one the command line already has. The menu never talks to the network.

use crate::tui::overlays::directory::DirectoryTab;

/// What Enter does to the highlighted row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Input {
    /// Run it as written.
    None,
    /// Open a prompt; an empty argument is allowed (the command has a default).
    Optional(Prefill),
    /// Open a prompt and refuse to run until something is typed.
    Required(Prefill),
}

/// What the prompt starts with, when the tab already knows the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Prefill {
    None,
    /// The highlighted project, team, or member id for the open tab.
    Selected,
    /// The highlighted pending invite id on the organization tab.
    Invite,
}

/// How much damage a command can do. Destructive rows need a second Enter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Risk {
    Normal,
    Destructive,
}

/// One CLI operation, as the menu describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Action {
    /// The group heading this row sits under.
    pub section: &'static str,
    /// The slash verb without its leading `/`, e.g. `projects rename`.
    pub command: &'static str,
    pub title: &'static str,
    /// The argument hint, rendered on the right of the row.
    pub usage: &'static str,
    pub detail: &'static str,
    pub input: Input,
    /// Extra text appended after the typed argument, e.g. ` --yes`.
    pub suffix: &'static str,
    pub risk: Risk,
}

impl Action {
    const fn input(self, input: Input) -> Self {
        Self { input, ..self }
    }

    const fn suffix(self, suffix: &'static str) -> Self {
        Self { suffix, ..self }
    }

    const fn destructive(self) -> Self {
        Self {
            risk: Risk::Destructive,
            ..self
        }
    }
}

const fn act(
    section: &'static str,
    command: &'static str,
    title: &'static str,
    usage: &'static str,
    detail: &'static str,
) -> Action {
    Action {
        section,
        command,
        title,
        usage,
        detail,
        input: Input::None,
        suffix: "",
        risk: Risk::Normal,
    }
}

/// Every `/projects` operation. Keep this in the same order as
/// `ProjectsCommand` in `cli.rs`; the coverage test compares the two.
const PROJECT_ACTIONS: &[Action] = &[
    act(
        "BROWSE",
        "projects list",
        "Refresh the project list",
        "list",
        "Read the org's projects again. Nothing is changed.",
    ),
    act(
        "BROWSE",
        "projects unassigned",
        "Sessions no project has claimed",
        "unassigned",
        "The queue the console calls \"awaiting a project\".",
    ),
    act(
        "ASSIGN",
        "projects use",
        "File this machine's sessions under a project",
        "use <id>",
        "The selected project is filled in; clear it from the command line with `use --clear`.",
    )
    .input(Input::Optional(Prefill::Selected)),
    act(
        "ASSIGN",
        "projects use",
        "Stop filing sessions under a project",
        "use --clear",
        "New sessions report as unassigned again.",
    ),
    act(
        "ASSIGN",
        "projects file",
        "File one recorded session",
        "file <session> [--project <id>]",
        "Files an already-recorded conversation; the project defaults to the current choice.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "MANAGE",
        "projects create",
        "Create a project",
        "create <name> [--visibility org|restricted]",
        "Owner or admin only. `restricted` keeps it off the org-wide list.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "MANAGE",
        "projects rename",
        "Rename the selected project",
        "rename <id> <name>",
        "The selected id is filled in; type the new name after it.",
    )
    .input(Input::Required(Prefill::Selected)),
    act(
        "MANAGE",
        "projects delete",
        "Delete the selected project",
        "delete <id> --yes",
        "Sessions are kept and become unassigned. `--yes` is supplied for you.",
    )
    .input(Input::Required(Prefill::Selected))
    .suffix(" --yes")
    .destructive(),
];

/// Every `/teams` operation, plus the local `/team` verbs that need no
/// account. Keep the cloud rows in `TeamsCommand` order.
const TEAM_ACTIONS: &[Action] = &[
    act(
        "BROWSE",
        "teams list",
        "Refresh the team list",
        "list",
        "Read the org's teams again. Nothing is changed.",
    ),
    act(
        "BROWSE",
        "teams members",
        "Open a team's people and projects",
        "members <id>",
        "The selected team is filled in; an empty argument opens the team picker.",
    )
    .input(Input::Optional(Prefill::Selected)),
    act(
        "BROWSE",
        "teams presence",
        "Who is active right now",
        "presence [--stale] [--sync]",
        "Live sessions for the team. `--sync` publishes this machine's presence.",
    )
    .input(Input::Optional(Prefill::None)),
    act(
        "JOIN & CREATE",
        "teams join",
        "Join an organization",
        "join <code>",
        "Accepts the invite code from your email; hyphens are optional.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "JOIN & CREATE",
        "teams create",
        "Create a team",
        "create <name>",
        "Creates a team inside the authenticated org.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "BOARD",
        "teams tasks",
        "The shared board",
        "tasks [--pending] [--in-progress] [--done]",
        "Lists tasks; add a flag to filter by state.",
    )
    .input(Input::Optional(Prefill::None)),
    act(
        "BOARD",
        "teams claim",
        "Claim a task",
        "claim <task-id>",
        "Takes ownership of a task so two people do not work the same one.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "BOARD",
        "teams release",
        "Release a claimed task",
        "release <task-id>",
        "Puts the task back on the board without completing it.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "BOARD",
        "teams handoff",
        "Hand a task to someone",
        "handoff <task-id> <target> [message]",
        "Transfers the task and records why it moved.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "BOARD",
        "teams review",
        "Request a review",
        "review <task-id> <reviewer> [message]",
        "Asks a named teammate to review the task.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "SHARED WORK",
        "teams lock",
        "Lock a path for exclusive editing",
        "lock <path> [--ttl <seconds>]",
        "Stops two sessions editing the same file. The lock expires; it never blocks forever.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "SHARED WORK",
        "teams inbox",
        "Your team inbox",
        "inbox [--broadcast] [--ack]",
        "Messages addressed to you. `--ack` acknowledges what is shown.",
    )
    .input(Input::Optional(Prefill::None)),
    act(
        "SHARED WORK",
        "teams audit",
        "Audit team activity",
        "audit [--range 7d] [--session <id>]",
        "Reads the recorded activity feed; nothing is sent to a model.",
    )
    .input(Input::Optional(Prefill::None)),
    act(
        "MEMORY",
        "teams namespace",
        "Show or set the team namespace",
        "namespace [name]",
        "No argument shows the current namespace; a name sets it.",
    )
    .input(Input::Optional(Prefill::None)),
    act(
        "MEMORY",
        "teams provenance",
        "Where team memories came from",
        "provenance [--limit <n>]",
        "A read-only attribution list for shared facts.",
    )
    .input(Input::Optional(Prefill::None)),
    act(
        "MEMORY",
        "teams disputed",
        "Disputed team memories",
        "disputed",
        "Facts two sources disagree about, so they can be settled instead of trusted blindly.",
    ),
    act(
        "MEMORY",
        "teams enforce",
        "Enforce team quotas",
        "enforce",
        "Applies the org's storage and namespace limits; reports what it refused.",
    ),
    act(
        "TRANSFER",
        "teams import-export",
        "Import or export a transcript",
        "import-export --from-claude <path> | --export <path>",
        "Moves a session between this machine and another agent's format.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "LOCAL · NO ACCOUNT",
        "team namespace",
        "Local vault namespaces",
        "namespace",
        "Namespaces that exist on this machine; no org or account involved.",
    ),
    act(
        "LOCAL · NO ACCOUNT",
        "team inbox",
        "Local proposal review inbox",
        "inbox",
        "Proposals waiting for a decision on this machine.",
    ),
    act(
        "LOCAL · NO ACCOUNT",
        "team attribution",
        "Local attribution",
        "attribution",
        "Who wrote what, as recorded here.",
    ),
    act(
        "LOCAL · NO ACCOUNT",
        "team memory",
        "Local team-memory availability",
        "memory",
        "Says plainly what local team memory can and cannot do.",
    ),
];

/// Every `/org` operation. Keep this in `OrgCommand` order; the coverage test
/// is what keeps a new verb from being invisible here.
const ORG_ACTIONS: &[Action] = &[
    act(
        "ORGANIZATION",
        "org show",
        "Refresh the organization facts",
        "show",
        "Name, plan, your role and the org's counts. Read only.",
    ),
    act(
        "ORGANIZATION",
        "org rename",
        "Rename the organization",
        "rename <name>",
        "Owner or admin only.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "ORGANIZATION",
        "org seats",
        "Seat usage",
        "seats",
        "How many seats are used and how many the plan allows.",
    ),
    act(
        "ORGANIZATION",
        "org sso",
        "Show SSO configuration",
        "sso",
        "The identity provider and its status, as the control plane reports it.",
    ),
    act(
        "MEMBERS",
        "org members",
        "The member roster",
        "members",
        "Everyone in the org with their role.",
    ),
    act(
        "MEMBERS",
        "org add-member",
        "Add an existing account",
        "add-member <email> [--role owner|admin|member]",
        "The account must already exist. For a new person, send an invite.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "MEMBERS",
        "org set-role",
        "Change a member's role",
        "set-role <user-id> <role>",
        "`owner`, `admin` or `member`. Copy the user id from the roster.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "MEMBERS",
        "org remove-member",
        "Remove a member",
        "remove-member <user-id>",
        "Also removes their project grants and API keys. Asks again before it runs.",
    )
    .input(Input::Required(Prefill::None))
    .destructive(),
    act(
        "INVITES",
        "org invites",
        "Pending invites",
        "invites",
        "Every invite that has not been accepted or withdrawn.",
    ),
    act(
        "INVITES",
        "org invite",
        "Invite someone by email",
        "invite [email] [--role <role>]",
        "Opens the invite form. The link and code are shown once and never written to a session.",
    )
    .input(Input::Optional(Prefill::None)),
    act(
        "INVITES",
        "org withdraw",
        "Withdraw an invite",
        "withdraw <id>",
        "The invite link stops working immediately. Asks again before it runs.",
    )
    .input(Input::Required(Prefill::Invite))
    .destructive(),
    act(
        "COMPLIANCE",
        "org ip-clause",
        "Show the IP clause",
        "ip-clause",
        "The org's current intellectual-property clause, verbatim.",
    ),
    act(
        "COMPLIANCE",
        "org dpa-clause",
        "Show the DPA clause",
        "dpa-clause",
        "The org's current data-processing agreement, verbatim.",
    ),
    act(
        "EXTENSIONS",
        "org extension-install",
        "Install an org extension",
        "extension-install <spec>",
        "Installs for the whole org, not just this machine.",
    )
    .input(Input::Required(Prefill::None)),
    act(
        "EXTENSIONS",
        "org extension-uninstall",
        "Uninstall an org extension",
        "extension-uninstall <name>",
        "Affects everyone in the org. Asks again before it runs.",
    )
    .input(Input::Required(Prefill::None))
    .destructive(),
    act(
        "NAMESPACE",
        "org namespace",
        "Show the vault namespace",
        "namespace",
        "The namespace org-shared memories are written under.",
    ),
    act(
        "NAMESPACE",
        "org namespace set",
        "Set the vault namespace",
        "namespace set <name>",
        "Changes where new org-shared facts land; existing facts stay where they are.",
    )
    .input(Input::Required(Prefill::None)),
];

/// The open tab already knows which id the next command should act on.
#[derive(Debug, Clone, Default)]
pub(crate) struct MenuContext {
    pub project: Option<String>,
    pub team: Option<String>,
    pub member: Option<String>,
    pub invite: Option<String>,
}

/// The verb tables are the one registry: chips print the few that apply to the
/// selection, `?` prints the rest, and the coverage test compares them with
/// `cli.rs`.
pub(crate) fn table(tab: DirectoryTab) -> &'static [Action] {
    match tab {
        DirectoryTab::Projects => PROJECT_ACTIONS,
        DirectoryTab::Teams => TEAM_ACTIONS,
        DirectoryTab::Organization => ORG_ACTIONS,
    }
}
