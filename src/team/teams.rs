//! `mn teams` — one org's teams, plus joining one by invite code.
//!
//! A **team** here is a group of people inside an org that decides who shares
//! work with whom (`/api/v1/teams`, the console's Teams page). It never grants a
//! role: the role an org member holds elsewhere is the `org_role` printed beside
//! them, and the permission to change a team is the server's own `can_manage`.
//!
//! That is a different noun from the **shared task board** `mn teams
//! claim|tasks|inbox` coordinate on: the board is work in flight, a team is
//! structure. Both live under `teams` because both are about a group of people,
//! but nothing here reads or writes board state, and the text says which is
//! which rather than leaving the reader to guess.
//!
//! Every row prints the team's id, because every other team command takes it.

use anyhow::{Context, Result};

use crate::context::AppContext;
use crate::output::Outcome;
use memnoth_cloud_client::{
    AcceptInviteResponse, Team, TeamDetail, TeamMember, TeamProject, TeamsResponse,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The org's recent activity, for the session's team section.
///
/// One request behind a signed-in client; the caller merges the rows with the
/// local coordination board. An unreachable plane is an empty feed, never a
/// startup failure — the local rows are still true.
pub fn remote_updates(
    ctx: &crate::context::AppContext,
    limit: i64,
) -> anyhow::Result<Vec<memnoth_cloud_client::UpdateItem>> {
    let client = crate::cloud::signed_in_client(ctx)?;
    Ok(client.updates(Some(limit))?.updates)
}

/// Run the `mn teams join` command.
pub fn join(ctx: &AppContext, args: &crate::cli::TeamsJoinArgs) -> Result<Outcome> {
    let client = crate::cloud::signed_in_client(ctx)?;

    let response: AcceptInviteResponse = client
        .accept_invite(&args.code)
        .context("failed to accept invite")?;

    let text = format!(
        "Joined organization {} as {}",
        response.org_id, response.role
    );
    let data = json!({
        "org_id": response.org_id,
        "role": response.role,
    });

    Ok(Outcome::new("teams.join", text, data))
}

/// The team vault on this machine, stated honestly.
///
/// A hosted team is a group of people in the org; the vault a local MCP
/// registration reads for a team is a file this machine owns
/// (`<home>/teams/<name>/vault.db`, the path `mn mcp add --local --team
/// <name>` resolves). Nothing syncs that file to the hosted org yet, so the
/// note says local-only rather than letting the shared name imply a shared
/// vault.
fn team_vault_note(ctx: &AppContext) -> String {
    team_vault_note_for_home(&ctx.home)
}

fn team_vault_note_for_home(home: &std::path::Path) -> String {
    format!(
        "\nTeam vault (this machine): {}<name>/vault.db — local-only; hosted sync \
         of this file is not wired yet. `mn vault sync --team <id>` syncs the \
         plaintext team belief projection, not the encrypted org snapshot.\n",
        home.join("teams").display()
    )
}

/// `mn teams list` — the org's teams, with what the caller may do with each.
pub fn list(ctx: &AppContext, _args: &crate::cli::TeamsListArgs) -> Result<Outcome> {
    let client = crate::cloud::signed_in_client(ctx)?;
    let response = client.teams()?;

    let data = json!({
        "teams": response.teams.iter().map(team_json).collect::<Vec<_>>(),
        "team_vault_dir": ctx.home.join("teams").display().to_string(),
        "team_vault_sync": "local-only",
    });

    Ok(Outcome::new(
        "teams.list",
        format!("{}{}", render_teams(&response), team_vault_note(ctx)),
        data,
    ))
}

/// `mn teams create <name>` — a new team, which the creator owns.
pub fn create(ctx: &AppContext, args: &crate::cli::TeamsCreateArgs) -> Result<Outcome> {
    // Refused here rather than at the server: the empty argument is on this
    // line, and the server's 400 names the field, not the command.
    let name = args.name.trim();
    anyhow::ensure!(
        !name.is_empty(),
        "a team needs a name: `mn teams create <name>`"
    );

    let client = crate::cloud::signed_in_client(ctx)?;
    let team = client.create_team(name)?;

    Ok(Outcome::new(
        "teams.create",
        render_created(&team),
        json!({ "team": team_json(&team) }),
    ))
}

/// `mn teams members <id>` — one team: its people, and the projects it reaches.
pub fn members(ctx: &AppContext, args: &crate::cli::TeamsMembersArgs) -> Result<Outcome> {
    let id = args.id.trim();
    anyhow::ensure!(
        !id.is_empty(),
        "a team id is required: `mn teams members <id>`"
    );

    let client = crate::cloud::signed_in_client(ctx)?;
    let detail = client.team(id)?;

    let data = json!({
        "team": team_json(&detail.team),
        "members": detail.members.iter().map(team_member_json).collect::<Vec<_>>(),
        "projects": detail.projects.iter().map(team_project_json).collect::<Vec<_>>(),
        "can_manage": detail.can_manage,
        "team_vault_dir": ctx.home.join("teams").display().to_string(),
        "team_vault_sync": "local-only",
    });

    Ok(Outcome::new(
        "teams.members",
        format!("{}{}", render_detail(&detail), team_vault_note(ctx)),
        data,
    ))
}

/// `mn teams rename <id> <name>` — creator or org admin. The server answers
/// with the full detail, so the confirmation shows what it now holds.
pub fn rename(ctx: &AppContext, args: &crate::cli::TeamsRenameArgs) -> Result<Outcome> {
    let id = args.id.trim();
    anyhow::ensure!(!id.is_empty(), "a team id is required");
    let name = args.name.trim();
    anyhow::ensure!(
        !name.is_empty(),
        "a team needs a name: `mn teams rename <id> <name>`"
    );

    let client = crate::cloud::signed_in_client(ctx)?;
    let detail = client.rename_team(id, name)?;

    Ok(Outcome::new(
        "teams.rename",
        format!(
            "Renamed team to {}\n{}",
            detail.team.name,
            team_vault_note(ctx)
        ),
        json!({ "team": team_json(&detail.team), "can_manage": detail.can_manage }),
    ))
}

/// `mn teams delete <id>` — destructive, so it asks first.
pub fn delete(ctx: &AppContext, args: &crate::cli::TeamsDeleteArgs) -> Result<Outcome> {
    let id = args.id.trim();
    anyhow::ensure!(!id.is_empty(), "a team id is required");

    let client = crate::cloud::signed_in_client(ctx)?;
    // Best effort label, like `mn projects delete`: decoration, not the write.
    let label = client
        .team(id)
        .ok()
        .map(|detail| format!("{} ({})", detail.team.name, detail.team.id))
        .unwrap_or_else(|| id.to_string());

    if args.dry_run {
        return Ok(Outcome::new(
            "teams.delete",
            format!("Would delete team {label}. Nothing was deleted.\n"),
            json!({ "dry_run": true, "would_delete": true, "deleted": false, "id": id }),
        ));
    }
    if !crate::output::confirm(
        &format!("Delete team {label}? Its projects are untouched."),
        args.yes,
    )? {
        return Ok(Outcome::new(
            "teams.delete",
            "Cancelled: nothing was deleted.\n",
            json!({ "cancelled": true }),
        ));
    }

    client.delete_team(id)?;

    Ok(Outcome::new(
        "teams.delete",
        format!("Deleted team {label}. Its projects are untouched.\n"),
        json!({ "deleted": true, "id": id }),
    ))
}

/// `mn teams add-member <id> <email>` — an account already in the org.
pub fn add_member(ctx: &AppContext, args: &crate::cli::TeamsAddMemberArgs) -> Result<Outcome> {
    let id = args.id.trim();
    anyhow::ensure!(!id.is_empty(), "a team id is required");
    let email = args.email.trim();
    anyhow::ensure!(!email.is_empty(), "an email address is required");

    let client = crate::cloud::signed_in_client(ctx)?;
    let detail = client.add_team_member(id, email)?;

    Ok(Outcome::new(
        "teams.add_member",
        render_detail(&detail),
        json!({
            "team": team_json(&detail.team),
            "members": detail.members.iter().map(team_member_json).collect::<Vec<_>>(),
            "can_manage": detail.can_manage,
        }),
    ))
}

/// `mn teams remove-member <id> <user-id>` — leave, or be removed by a manager.
///
/// Destructive, so it asks first, the way `mn teams delete` does: the question
/// names the team and the person, `--dry-run` reports without writing, and a
/// stdin that cannot answer is a refusal rather than a silent removal.
pub fn remove_member(
    ctx: &AppContext,
    args: &crate::cli::TeamsRemoveMemberArgs,
) -> Result<Outcome> {
    remove_member_with(ctx, args, crate::output::confirm)
}

/// The question is a parameter so a refusal and a cancelled answer are testable
/// without a terminal and without a plane.
fn remove_member_with(
    ctx: &AppContext,
    args: &crate::cli::TeamsRemoveMemberArgs,
    confirm: impl FnOnce(&str, bool) -> std::result::Result<bool, crate::output::ErrorOutcome>,
) -> Result<Outcome> {
    let id = args.id.trim();
    anyhow::ensure!(!id.is_empty(), "a team id is required");
    let user_id = args.user_id.trim();
    anyhow::ensure!(!user_id.is_empty(), "a user id is required");

    // A dry run and a refusal both answer before a client exists, so neither can
    // reach the plane. "Nothing was removed" is then a fact, not a promise.
    if args.dry_run {
        return Ok(Outcome::new(
            "teams.remove_member",
            render_removal_dry_run(id, user_id),
            json!({
                "dry_run": true,
                "would_remove": true,
                "id": id,
                "user_id": user_id,
            }),
        ));
    }
    if !confirm(&removal_prompt(id, user_id), args.yes)? {
        return Ok(Outcome::new(
            "teams.remove_member",
            "Cancelled: nobody was removed.\n",
            json!({ "cancelled": true, "id": id, "user_id": user_id }),
        ));
    }

    let client = crate::cloud::signed_in_client(ctx)?;
    let detail = client.remove_team_member(id, user_id)?;

    Ok(Outcome::new(
        "teams.remove_member",
        render_detail(&detail),
        json!({
            "team": team_json(&detail.team),
            "members": detail.members.iter().map(team_member_json).collect::<Vec<_>>(),
            "can_manage": detail.can_manage,
        }),
    ))
}

/// The question a removal asks.
///
/// The consequence is stated because it is what a person needs before answering:
/// the team, its projects and the person's org role all survive this.
fn removal_prompt(id: &str, user_id: &str) -> String {
    format!(
        "Remove {user_id} from team {id}? The team, its projects and their org role are untouched."
    )
}

fn render_removal_dry_run(id: &str, user_id: &str) -> String {
    format!(
        "Would remove {user_id} from team {id}.\n\
         The team, its projects and their org role are untouched.\n\
         Nothing was removed.\n"
    )
}

/* ----------------------------- project spaces ----------------------------- */

/// One local project space: a named grouping of projects owned by one team.
///
/// Slice 1 is the local type and its pure rules; slice 2 adds local
/// persistence (`save_space` / `load_space` / `list_spaces` below). Nothing
/// here is synced or shown yet. A space *references* its projects by id
/// in `project_refs`; it never copies a project's vault or graph. The full
/// hosted design (manifest versions, pins, policy) lands in later slices.
///
/// `owner_team` is the owning team's name, not its id: local team vaults are
/// keyed by name (`<home>/teams/<name>/vault.db`), and a space's vault nests
/// under its owner's directory so the two never collide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSpace {
    /// Caller-assigned identity of the space. Opaque to this module beyond
    /// being one non-empty component: uniqueness is the caller's store's job.
    pub id: String,
    /// Display name; also the space's directory segment (see `vault_path`).
    pub name: String,
    /// The owning team's name — its segment under `<home>/teams/`.
    pub owner_team: String,
    /// Member project refs, in the order they were added, without duplicates.
    pub project_refs: Vec<String>,
}

impl ProjectSpace {
    /// A new, empty space. Id, name, and owner team are trimmed and checked
    /// by [`ProjectSpace::validate`]; projects join afterwards with
    /// [`ProjectSpace::add_project`].
    pub fn new(id: &str, name: &str, owner_team: &str) -> Result<Self> {
        let space = Self {
            id: id.trim().to_string(),
            name: name.trim().to_string(),
            owner_team: owner_team.trim().to_string(),
            project_refs: Vec::new(),
        };
        space.validate()?;
        Ok(space)
    }

    /// The space's invariants, checked without changing it.
    ///
    /// Id, name, and owner team follow the team-name rule used by `create`
    /// and `rename` above — trimmed and non-empty — and must each be a single
    /// path component (no separators, `.`/`..`, or control characters),
    /// because a name becomes a directory segment under `<home>/teams/`, the
    /// same restriction the local team-vault registration applies to a team
    /// name. Project refs must be non-empty once trimmed and free of
    /// duplicates.
    pub fn validate(&self) -> Result<()> {
        space_component(&self.id, "an id")?;
        space_component(&self.name, "a name")?;
        space_component(&self.owner_team, "an owner team")?;
        let mut seen: Vec<&str> = Vec::new();
        for project_ref in &self.project_refs {
            let project_ref = project_ref.trim();
            anyhow::ensure!(
                !project_ref.is_empty(),
                "a project space cannot hold an empty project ref"
            );
            anyhow::ensure!(
                !seen.contains(&project_ref),
                "duplicate project ref `{project_ref}`"
            );
            seen.push(project_ref);
        }
        Ok(())
    }

    /// Add a project ref. Adding one already present changes nothing and
    /// reports `Ok(false)`; a new ref reports `Ok(true)`.
    pub fn add_project(&mut self, project_ref: &str) -> Result<bool> {
        let project_ref = project_ref.trim();
        anyhow::ensure!(!project_ref.is_empty(), "a project ref is required");
        if self.has_project(project_ref) {
            return Ok(false);
        }
        self.project_refs.push(project_ref.to_string());
        Ok(true)
    }

    /// Remove a project ref. Removing one that is not a member changes
    /// nothing and reports `false`, so the call is safe to repeat.
    pub fn remove_project(&mut self, project_ref: &str) -> bool {
        let project_ref = project_ref.trim();
        let before = self.project_refs.len();
        self.project_refs.retain(|held| held.trim() != project_ref);
        self.project_refs.len() != before
    }

    /// Whether the ref is already a member, ignoring surrounding whitespace.
    pub fn has_project(&self, project_ref: &str) -> bool {
        let project_ref = project_ref.trim();
        self.project_refs
            .iter()
            .any(|held| held.trim() == project_ref)
    }

    /// The space-local vault for this space on this machine:
    /// `<home>/teams/<owner_team>/spaces/<name>/vault.db`.
    ///
    /// It nests under the owner team's directory, beside — never instead of —
    /// the team's own `vault.db`, whose path is unchanged. Derived from the
    /// current names, so it is a pure function of `home` and the validated
    /// space; nothing creates the directory here.
    pub fn vault_path(&self, home: &Path) -> Result<PathBuf> {
        self.validate()?;
        Ok(home
            .join("teams")
            .join(self.owner_team.trim())
            .join("spaces")
            .join(self.name.trim())
            .join("vault.db"))
    }
}

/// One validated segment of a project space: trimmed, non-empty, and a
/// single path component. `what` completes the sentence "needs …".
fn space_component<'a>(value: &'a str, what: &str) -> Result<&'a str> {
    let value = value.trim();
    anyhow::ensure!(!value.is_empty(), "a project space needs {what}");
    anyhow::ensure!(
        value != "." && value != ".." && !value.contains(['/', '\\']),
        "{what} must be a single name, not a path: `{value}`"
    );
    anyhow::ensure!(
        !value.chars().any(char::is_control) && !Path::new(value).is_absolute(),
        "{what} must be a single name, not a path: `{value}`"
    );
    Ok(value)
}

/* --------------------------- project space store --------------------------- */

/// The directory one space lives in: `<home>/teams/<owner>/spaces/<name>/`.
fn space_dir(home: &Path, owner_team: &str, name: &str) -> Result<PathBuf> {
    let owner_team = space_component(owner_team, "an owner team")?;
    let name = space_component(name, "a name")?;
    Ok(home
        .join("teams")
        .join(owner_team)
        .join("spaces")
        .join(name))
}

/// The directory holding every space of one owner team:
/// `<home>/teams/<owner>/spaces/`.
fn spaces_dir(home: &Path, owner_team: &str) -> Result<PathBuf> {
    let owner_team = space_component(owner_team, "an owner team")?;
    Ok(home.join("teams").join(owner_team).join("spaces"))
}

/// The file a space is persisted as, inside [`space_dir`].
fn space_file_path(home: &Path, owner_team: &str, name: &str) -> Result<PathBuf> {
    Ok(space_dir(home, owner_team, name)?.join("space.json"))
}

/// Persist one space as `<home>/teams/<owner_team>/spaces/<name>/space.json`,
/// beside the `vault.db` [`ProjectSpace::vault_path`] derives, and return
/// that path.
///
/// Validation runs first, before any directory is created, so a refused
/// space leaves nothing behind. The write is temp-then-rename with a
/// pid-bearing temp name (the pattern `save_cwd` in `session.rs` uses), so a
/// crash leaves the previous `space.json` intact instead of a half-written
/// one, and a failed rename removes the temp file rather than littering.
pub fn save_space(home: &Path, space: &ProjectSpace) -> Result<PathBuf> {
    space.validate()?;
    let path = space_file_path(home, &space.owner_team, &space.name)?;
    let parent = path
        .parent()
        .context("a project space path has no parent")?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("cannot create {}", parent.display()))?;
    let bytes = serde_json::to_vec_pretty(space).context("cannot serialise project space")?;
    let temporary = path.with_extension(format!("json.tmp-{}", std::process::id()));
    std::fs::write(&temporary, &bytes)
        .with_context(|| format!("cannot write {}", temporary.display()))?;
    if let Err(error) = std::fs::rename(&temporary, &path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error).with_context(|| format!("cannot replace {}", path.display()));
    }
    Ok(path)
}

/// Load the space named `name` under `owner_team`, as [`save_space`] wrote it.
///
/// The owner team and name are checked as single path components before the
/// path is built, and the loaded space must pass
/// [`ProjectSpace::validate`] and name the space that was asked for — a file
/// that was moved, renamed, or hand-edited to describe a different space is
/// refused rather than silently returned under the requested name.
pub fn load_space(home: &Path, owner_team: &str, name: &str) -> Result<ProjectSpace> {
    let owner_team = space_component(owner_team, "an owner team")?;
    let name = space_component(name, "a name")?;
    let path = space_file_path(home, owner_team, name)?;
    let bytes = std::fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
    let space: ProjectSpace = serde_json::from_slice(&bytes)
        .with_context(|| format!("{} is not a valid project space", path.display()))?;
    space.validate()?;
    anyhow::ensure!(
        space.owner_team.trim() == owner_team && space.name.trim() == name,
        "project space file {} names a different space ({} / {})",
        path.display(),
        space.owner_team,
        space.name
    );
    Ok(space)
}

/// Every space persisted for one owner team, sorted by name.
///
/// A missing spaces directory is an empty list — no space has been saved for
/// this team yet, which is the ordinary first-use case. Anything else that
/// cannot be read or parsed propagates as an error rather than being
/// silently skipped, so a corrupt or half-written entry cannot masquerade as
/// a shorter, plausible-looking list. Entries that are not directories are
/// not spaces and are ignored.
pub fn list_spaces(home: &Path, owner_team: &str) -> Result<Vec<ProjectSpace>> {
    let owner_team = space_component(owner_team, "an owner team")?;
    let dir = spaces_dir(home, owner_team)?;
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Vec::new());
        }
        Err(error) => {
            return Err(error).with_context(|| format!("cannot read {}", dir.display()));
        }
    };

    let mut spaces = Vec::new();
    for entry in entries {
        let entry = entry.with_context(|| format!("cannot read {}", dir.display()))?;
        let is_dir = entry
            .file_type()
            .with_context(|| format!("cannot read {}", entry.path().display()))?
            .is_dir();
        if !is_dir {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_str().with_context(|| {
            format!(
                "directory {} is not a valid project space name",
                entry.path().display()
            )
        })?;
        spaces.push(load_space(home, owner_team, name)?);
    }
    spaces.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(spaces)
}

/* ---------------------------------- views ---------------------------------- */

/// A one-line summary of a team's size, for callers that only have the counts.
///
/// Pure: it reads no state, formats the two numbers verbatim, and emits exactly
/// one line with no trailing newline.
pub fn render_team_summary(members: usize, pending: usize) -> String {
    format!("team members={members} pending={pending}")
}

/// The integer percentage of members whose invitations are still pending.
///
/// Pure: no I/O, no clock, no state. The multiply and divide run through a
/// `u128` so `pending * 100` cannot overflow even at `usize::MAX`. A zero
/// member count is defined as zero rather than a divide-by-zero, and the
/// result is clamped to 100 so inconsistent counts (more pending than
/// members) never report more than the whole team.
pub fn pending_ratio(members: usize, pending: usize) -> u32 {
    if members == 0 {
        return 0;
    }
    let percent = (pending as u128) * 100 / (members as u128);
    percent.min(100) as u32
}

/// The blocked share: the integer percentage of members still holding a
/// pending invitation, which is the headcount form of the `blocked` state in
/// [`team_state`].
///
/// Pure: no I/O, no clock, no state. The multiply and divide run through a
/// `u128` so `pending * 100` cannot overflow even at `usize::MAX`. A zero
/// member count is defined as zero rather than a divide-by-zero, and the
/// result is clamped to 100 so inconsistent counts (more pending than
/// members) never report more than the whole team.
pub fn blocked_ratio(members: usize, pending: usize) -> u32 {
    if members == 0 {
        return 0;
    }
    let percent = (pending as u128) * 100 / (members as u128);
    percent.min(100) as u32
}

/// The integer percentage of members whose invitations are no longer pending.
///
/// Pure: no I/O, no clock, no state. The complement of [`pending_ratio`], but
/// computed directly as `(members - pending) / members` so it stays an exact
/// integer percent: truncation, not rounding. The multiply and divide run
/// through a `u128` so `(members - pending) * 100` cannot overflow even at
/// `usize::MAX`. A zero member count is defined as zero rather than a
/// divide-by-zero, a pending count above the member count saturates to zero
/// complete (never an unsigned underflow or a negative share), and the result
/// is clamped to 100.
pub fn complete_ratio(members: usize, pending: usize) -> u32 {
    if members == 0 {
        return 0;
    }
    let complete = (members as u128).saturating_sub(pending as u128);
    let percent = complete * 100 / (members as u128);
    percent.min(100) as u32
}

/// The state of a team from its two headcounts alone.
///
/// Pure: no I/O, no clock, no state. The result is one of exactly four labels,
/// decided in this order so the first match wins: `empty` when `members == 0`
/// (whatever `pending` is); `blocked` when `pending >= members`; `ready` when
/// `pending == 0`; otherwise `active`. The order matters — an empty team is
/// `empty` even when `pending` would satisfy a later branch, and a team with
/// every seat pending is `blocked` before `ready` could apply.
///
/// Only `==` and `>=` are used, so every `usize` input, `usize::MAX` included,
/// is safe: no arithmetic, no overflow, no divide-by-zero.
pub fn team_state(members: usize, pending: usize) -> &'static str {
    if members == 0 {
        "empty"
    } else if pending >= members {
        "blocked"
    } else if pending == 0 {
        "ready"
    } else {
        "active"
    }
}

/// A team's state label, spelled as a composition of [`team_state`].
///
/// Pure: no I/O, no clock, no state. It delegates to [`team_state`] verbatim and
/// duplicates none of its comparisons, so it cannot disagree with the canonical
/// label: `empty`, `blocked`, `ready`, or `active`, in that match order. Safe for
/// every `usize` input, `usize::MAX` included.
pub fn team_state_label(members: usize, pending: usize) -> &'static str {
    team_state(members, pending)
}

/// A short label for a percentage: how much of a whole is present.
///
/// Pure: no I/O, no clock, no state. Exactly three labels — `none` for 0,
/// `full` for 100, and `partial` for every other value (1–99 and anything
/// above 100). Only `==` is used, so every `u32` input, `u32::MAX` included,
/// is safe: no arithmetic, no overflow.
pub fn ratio_label(ratio: u32) -> &'static str {
    if ratio == 0 {
        "none"
    } else if ratio == 100 {
        "full"
    } else {
        "partial"
    }
}

/// A one-line ratio summary, for callers that only have the two headcounts.
///
/// Pure: no I/O, no clock, no state. Both the label and the percentage are
/// taken from a single call to [`pending_ratio`] — the one source of truth —
/// so they cannot disagree: the label is [`ratio_label`] of that same
/// percentage. Safe for every `usize` input, `usize::MAX` included, because
/// [`pending_ratio`] scales through `u128` and clamps to 100.
pub fn render_ratio_summary(members: usize, pending: usize) -> String {
    let percent = pending_ratio(members, pending);
    format!("ratio: {} ({}%)", ratio_label(percent), percent)
}

/// A one-line health summary from the two headcounts alone.
///
/// Pure: no I/O, no clock, no state. The state label comes from
/// [`team_state_label`] and the percentage from [`pending_ratio`] — each called
/// once, so the line cannot disagree with either single source of truth and
/// no label or ratio is re-derived here. Safe for every `usize` input,
/// `usize::MAX` included, because both delegates are total.
pub fn render_team_health(members: usize, pending: usize) -> String {
    format!(
        "health: {} ({}%)",
        team_state_label(members, pending),
        pending_ratio(members, pending)
    )
}

/// A tally of teams in each of the four [`team_state`] states.
///
/// The four fields are disjoint labels: each `(members, pending)` row belongs
/// to exactly one of them, so a tally partitions the table it was built from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StateCounts {
    pub empty: usize,
    pub blocked: usize,
    pub ready: usize,
    pub active: usize,
}

/// Tally a table of team headcounts by their [`team_state`].
///
/// Pure: no I/O, no clock, no state. Every row is classified by exactly one
/// call to [`team_state`] — the canonical label — and increments that one
/// counter with `saturating_add`, so no count can overflow. `usize::MAX`
/// members or pending values are safe too: [`team_state`] uses only `==` and
/// `>=` and does no arithmetic. The four counters therefore partition the
/// table: absent an impossible overflow, they sum to `rows.len()`.
pub fn state_counts(rows: &[(usize, usize)]) -> StateCounts {
    let mut counts = StateCounts::default();
    for &(members, pending) in rows {
        match team_state(members, pending) {
            "empty" => counts.empty = counts.empty.saturating_add(1),
            "blocked" => counts.blocked = counts.blocked.saturating_add(1),
            "ready" => counts.ready = counts.ready.saturating_add(1),
            "active" => counts.active = counts.active.saturating_add(1),
            other => unreachable!("team_state returned an unknown label: {other}"),
        }
    }
    counts
}

/// The total number of rows a [`StateCounts`] tally partitions.
///
/// Pure: no I/O, no clock, no state. It composes the four disjoint fields with
/// chained `saturating_add`, so an extreme field saturates to `usize::MAX`
/// instead of wrapping the total. For a tally built by [`state_counts`] the
/// four fields partition the table, so this is the row count absent an
/// impossible overflow.
pub fn state_total(counts: &StateCounts) -> usize {
    counts
        .empty
        .saturating_add(counts.blocked)
        .saturating_add(counts.ready)
        .saturating_add(counts.active)
}

/// The empty share of a [`StateCounts`] tally, as an integer percentage.
///
/// Pure: no I/O, no clock, no state. The percentage is `empty * 100 / total`,
/// where `total` is [`state_total`] of the four disjoint fields — the only way
/// the total is derived here. The multiply and divide run through a `u128` so
/// `empty * 100` cannot overflow even at `usize::MAX`. An empty tally
/// (`total == 0`) is defined as zero rather than a divide-by-zero, and the
/// result is clamped to 100 so it never exceeds the whole even if the fields
/// are inconsistent.
pub fn empty_share(counts: &StateCounts) -> u32 {
    let total = state_total(counts);
    if total == 0 {
        return 0;
    }
    let percent = (counts.empty as u128) * 100 / (total as u128);
    percent.min(100) as u32
}

/// A short label for the empty share of a [`StateCounts`] tally.
///
/// Pure: no I/O, no clock, no state. It composes [`empty_share`] — the one
/// source of truth for the empty percentage — with [`ratio_label`], so the
/// label cannot disagree with the share: `none` when the share is 0, `partial`
/// for 1–99, and `full` at 100. No arithmetic or classification is re-derived
/// here. Safe for every tally, `usize::MAX` fields included, because
/// [`empty_share`] scales through `u128`, clamps to 100, and defines an empty
/// tally as zero.
pub fn empty_label(counts: &StateCounts) -> &'static str {
    ratio_label(empty_share(counts))
}

/// The blocked share of a [`StateCounts`] tally, as an integer percentage.
///
/// Pure: no I/O, no clock, no state. The percentage is `blocked * 100 / total`,
/// where `total` is [`state_total`] of the four disjoint fields. The multiply
/// and divide run through a `u128` so `blocked * 100` cannot overflow even at
/// `usize::MAX`. An empty tally (`total == 0`) is defined as zero rather than a
/// divide-by-zero, and the result is clamped to 100 so it never exceeds the
/// whole even if the fields are inconsistent.
pub fn blocked_share(counts: &StateCounts) -> u32 {
    let total = state_total(counts);
    if total == 0 {
        return 0;
    }
    let percent = (counts.blocked as u128) * 100 / (total as u128);
    percent.min(100) as u32
}

/// A short label for the blocked share of a [`StateCounts`] tally.
///
/// Pure: no I/O, no clock, no state. It composes [`blocked_share`] — the one
/// source of truth for the blocked percentage — with [`ratio_label`], so the
/// label cannot disagree with the share: `none` when the share is 0, `partial`
/// for 1–99, and `full` at 100. No arithmetic or classification is re-derived
/// here. Safe for every tally, `usize::MAX` fields included, because
/// [`blocked_share`] scales through `u128`, clamps to 100, and defines an empty
/// tally as zero.
pub fn blocked_label(counts: &StateCounts) -> &'static str {
    ratio_label(blocked_share(counts))
}

/// The ready share of a [`StateCounts`] tally, as an integer percentage.
///
/// Pure: no I/O, no clock, no state. The percentage is `ready * 100 / total`,
/// where `total` is [`state_total`] of the four disjoint fields — the only way
/// the total is derived here. The multiply and divide run through a `u128` so
/// `ready * 100` cannot overflow even at `usize::MAX`. An empty tally
/// (`total == 0`) is defined as zero rather than a divide-by-zero, and the
/// result is clamped to 100 so it never exceeds the whole even if the fields
/// are inconsistent.
pub fn ready_share(counts: &StateCounts) -> u32 {
    let total = state_total(counts);
    if total == 0 {
        return 0;
    }
    let percent = (counts.ready as u128) * 100 / (total as u128);
    percent.min(100) as u32
}

/// A short label for the ready share of a [`StateCounts`] tally.
///
/// Pure: no I/O, no clock, no state. It composes [`ready_share`] — the one
/// source of truth for the ready percentage — with [`ratio_label`], so the
/// label cannot disagree with the share: `none` when the share is 0, `partial`
/// for 1–99, and `full` at 100. No arithmetic or classification is re-derived
/// here. Safe for every tally, `usize::MAX` fields included, because
/// [`ready_share`] scales through `u128`, clamps to 100, and defines an empty
/// tally as zero.
pub fn ready_label(counts: &StateCounts) -> &'static str {
    ratio_label(ready_share(counts))
}

/// The active share of a [`StateCounts`] tally, as an integer percentage.
///
/// Pure: no I/O, no clock, no state. The percentage is `active * 100 / total`,
/// where `total` is [`state_total`] of the four disjoint fields — the only way
/// the total is derived here. The multiply and divide run through a `u128` so
/// `active * 100` cannot overflow even at `usize::MAX`. An empty tally
/// (`total == 0`) is defined as zero rather than a divide-by-zero, and the
/// result is clamped to 100 so it never exceeds the whole even if the fields
/// are inconsistent.
pub fn active_share(counts: &StateCounts) -> u32 {
    let total = state_total(counts);
    if total == 0 {
        return 0;
    }
    let percent = (counts.active as u128) * 100 / (total as u128);
    percent.min(100) as u32
}

/// A short label for the active share of a [`StateCounts`] tally.
///
/// Pure: no I/O, no clock, no state. It composes [`active_share`] — the one
/// source of truth for the active percentage — with [`ratio_label`], so the
/// label cannot disagree with the share: `none` when the share is 0, `partial`
/// for 1–99, and `full` at 100. No arithmetic or classification is re-derived
/// here. Safe for every tally, `usize::MAX` fields included, because
/// [`active_share`] scales through `u128`, clamps to 100, and defines an empty
/// tally as zero.
pub fn active_label(counts: &StateCounts) -> &'static str {
    ratio_label(active_share(counts))
}

/// A one-line share summary of a [`StateCounts`] tally, in blocked/ready/
/// active/empty order.
///
/// Pure: no I/O, no clock, no state. All four percentages come from one call
/// each to the four share helpers — [`blocked_share`], [`ready_share`],
/// [`active_share`], [`empty_share`] — the four sources of truth, so the line
/// cannot disagree with any of them and adds no arithmetic of its own. Safe
/// for every tally, `usize::MAX` fields included, because each delegate scales
/// through `u128`, clamps to 100, and defines an empty tally as zero.
pub fn share_summary(counts: &StateCounts) -> String {
    format!(
        "blocked={}% ready={}% active={}% empty={}%",
        blocked_share(counts),
        ready_share(counts),
        active_share(counts),
        empty_share(counts)
    )
}

/// A labelled one-line share summary of a [`StateCounts`] tally.
///
/// Pure: no I/O, no clock, no state. It delegates to [`share_summary`] verbatim
/// and adds only the `share: ` prefix, so the line cannot disagree with the
/// canonical summary and performs no arithmetic or classification of its own.
/// Safe for every tally, `usize::MAX` fields included, because [`share_summary`]
/// is total.
pub fn render_share_summary(counts: &StateCounts) -> String {
    format!("share: {}", share_summary(counts))
}

/// A one-line summary of a table of team headcounts.
///
/// Pure: no I/O, no clock, no state. The five numbers come from one
/// [`state_counts`] tally and one [`state_total`] — the two sources of truth —
/// so the line cannot disagree with either: the four state counts are printed
/// verbatim and `total` is the row count they partition. No state label is
/// re-derived here. Safe for every input, `usize::MAX` included, because both
/// delegates are total and the counters use saturating arithmetic.
pub fn state_rows_summary(rows: &[(usize, usize)]) -> String {
    let counts = state_counts(rows);
    format!(
        "total={} empty={} blocked={} ready={} active={}",
        state_total(&counts),
        counts.empty,
        counts.blocked,
        counts.ready,
        counts.active
    )
}

/// The distinct state labels present in a [`StateCounts`] tally, in fixed order.
///
/// Pure: no I/O, no clock, no state, and no new labels. The labels are taken,
/// in this order, from [`blocked_label`], [`ready_label`], [`active_label`],
/// and [`empty_label`] — the same order [`share_summary`] uses — and only the
/// first occurrence of each is kept, so the result is a deduplicated list in
/// that fixed order rather than a set with an arbitrary iteration order. Every
/// emitted label is one of `none`, `partial`, or `full`, exactly as the four
/// delegates produce: this helper invents no label of its own. Safe for every
/// tally, `usize::MAX` fields included, because each delegate is total.
pub fn state_label_set(counts: &StateCounts) -> Vec<&'static str> {
    let mut labels = Vec::new();
    for label in [
        blocked_label(counts),
        ready_label(counts),
        active_label(counts),
        empty_label(counts),
    ] {
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    labels
}

/// The list, or a sentence that says what to do next.
///
/// An empty table is indistinguishable from a broken one, so an org with no
/// teams gets prose and both ways to make one.
fn render_teams(response: &TeamsResponse) -> String {
    if response.teams.is_empty() {
        return format!(
            "No teams in this org yet.\n\nCreate one with `mn teams create <name>`, or in the \
             console: {}\n",
            crate::context::console_url("teams")
        );
    }

    let mut out = format!("Teams ({})\n\n", response.teams.len());
    for team in &response.teams {
        out.push_str(&render_row(team));
    }

    out.push_str(&format!(
        "\nOne team's people: `mn teams members <id>` · new team: `mn teams create <name>`\n\
         Console: {}\n",
        crate::context::console_url("teams")
    ));
    out
}

/// One team: the name for reading, then the facts every other command needs.
fn render_row(team: &Team) -> String {
    let mut markers = Vec::new();
    if team.is_member {
        markers.push("yours");
    }
    if team.can_manage {
        markers.push("can manage");
    }
    // Only when true: a list of `not yours · cannot manage` on every row is
    // noise, and the absence of a marker is the ordinary case.
    let suffix = if markers.is_empty() {
        String::new()
    } else {
        format!(" · {}", markers.join(" · "))
    };

    format!(
        "{}\n  id {} · {} member(s) · {} project(s){suffix}\n",
        team.name, team.id, team.member_count, team.project_count
    )
}

/// The mint view: what was made, and where to go next.
fn render_created(team: &Team) -> String {
    format!(
        "Created team {} ({})\n  {} member(s) · {} project(s)\n\
         \nAdd people with `mn teams add-member <id> <email>`; grant projects with \
         `mn projects access grant <id> --team <id> --level <level>` or in the console: {}\n",
        team.name,
        team.id,
        team.member_count,
        team.project_count,
        crate::context::console_url("teams")
    )
}

/// One team in full: who is in it, and what it can reach.
fn render_detail(detail: &TeamDetail) -> String {
    let team = &detail.team;
    let mut out = String::new();

    out.push_str(&format!("{}\n", team.name));
    out.push_str(&format!(
        "{}\n\n",
        "=".repeat(team.name.chars().count().max(1))
    ));

    out.push_str(&format!("Id: {}\n", team.id));
    out.push_str(&format!(
        "Members: {}   Projects: {}\n",
        team.member_count, team.project_count
    ));
    if team.is_member {
        out.push_str("You are in this team.\n");
    }

    // The server computed this; printing the org role instead would let the
    // text promise an action the API then refuses.
    if detail.can_manage {
        out.push_str(
            "This credential can change the team (`mn teams rename|delete|add-member|remove-member`, or in the console).\n",
        );
    } else {
        out.push_str("This credential cannot change the team — its creator or an org admin can.\n");
    }

    out.push_str("\nMembers\n");
    if detail.members.is_empty() {
        out.push_str("  none yet\n");
    }
    for member in &detail.members {
        out.push_str(&format!("  {}\n", member_line(member)));
    }

    // The projects a team reaches are its reason to exist, so an empty list is
    // stated rather than left as a heading with nothing under it.
    out.push_str("\nProjects\n");
    if detail.projects.is_empty() {
        out.push_str("  none — a team reaches a project only through a grant\n");
    }
    for project in &detail.projects {
        out.push_str(&format!("  {} ({})\n", project.name, project.level));
    }

    out.push_str(&format!(
        "\nConsole: {}\n",
        crate::context::console_url("teams")
    ));
    out
}

/// One member: the address for reading, the id the member routes take.
///
/// `org_role` is the role they hold in the *org*, which is what decides what
/// they may do outside this team; the team itself grants nothing.
fn member_line(member: &TeamMember) -> String {
    let name = if member.name.is_empty() {
        String::new()
    } else {
        format!("  ({})", member.name)
    };
    format!(
        "{email}  org role {role}  {id}{name}",
        email = member.email,
        role = member.org_role,
        id = member.user_id
    )
}

/* --------------------------------- shapes ---------------------------------- */

fn team_json(team: &Team) -> Value {
    json!({
        "id": team.id,
        "name": team.name,
        "project_count": team.project_count,
        "member_count": team.member_count,
        "is_member": team.is_member,
        "can_manage": team.can_manage,
        "created_by": team.created_by,
        "created_by_email": team.created_by_email,
        "created_at": team.created_at,
    })
}

fn team_member_json(member: &TeamMember) -> Value {
    json!({
        "user_id": member.user_id,
        "email": member.email,
        "name": member.name,
        "org_role": member.org_role,
    })
}

fn team_project_json(project: &TeamProject) -> Value {
    json!({
        "id": project.id,
        "name": project.name,
        "level": project.level,
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    fn team(name: &str, member_count: i64, project_count: i64) -> Team {
        Team {
            id: "4f2a9c10-0000-4000-8000-000000000003".into(),
            name: name.into(),
            project_count,
            member_count,
            is_member: false,
            can_manage: false,
            created_by: Some("6f1c2b7a-0000-4000-8000-000000000001".into()),
            created_by_email: Some("owner@example.com".into()),
            created_at: "2026-03-01T00:00:00Z".into(),
        }
    }

    #[test]
    fn team_summary_is_exactly_one_line_with_both_counts() {
        assert_eq!(render_team_summary(3, 1), "team members=3 pending=1");
    }

    #[test]
    fn team_summary_handles_zero_and_multidigit_counts_exactly() {
        assert_eq!(render_team_summary(0, 0), "team members=0 pending=0");
        assert_eq!(render_team_summary(12, 0), "team members=12 pending=0");
        assert_eq!(render_team_summary(0, 7), "team members=0 pending=7");
        assert_eq!(
            render_team_summary(1234, 5678),
            "team members=1234 pending=5678"
        );
        // No trailing newline, no leading/trailing whitespace.
        let text = render_team_summary(9, 4);
        assert_eq!(text.lines().count(), 1);
        assert!(!text.contains('\n'));
        assert_eq!(text.trim(), text);
    }

    #[test]
    fn pending_ratio_is_an_exact_integer_percent() {
        // (members, pending, expected percent) — truncation, not rounding.
        let cases = [
            (0usize, 0usize, 0u32), // empty: no divide-by-zero
            (0, 7, 0),              // empty: pending alone forms no ratio
            (10, 0, 0),             // none pending
            (10, 1, 10),            // partial
            (3, 1, 33),             // truncates 33.33 → 33
            (3, 2, 66),             // truncates 66.66 → 66
            (4, 1, 25),
            (10, 10, 100),                 // full
            (10, 15, 100),                 // over: clamped to 100
            (1, usize::MAX, 100),          // over: u128 intermediate avoids overflow
            (usize::MAX, usize::MAX, 100), // max/max = exactly 100
            (usize::MAX, 1, 0),            // tiny fraction of max truncates to 0
        ];
        for (members, pending, expected) in cases {
            assert_eq!(
                pending_ratio(members, pending),
                expected,
                "members={members} pending={pending}"
            );
        }
    }

    #[test]
    fn blocked_ratio_is_an_exact_integer_percent() {
        // (members, pending, expected percent) — truncation, not rounding.
        let cases = [
            (0usize, 0usize, 0u32), // empty: no divide-by-zero
            (0, 7, 0),              // empty: pending alone forms no ratio
            (10, 0, 0),             // none blocked
            (10, 1, 10),            // partial
            (3, 1, 33),             // truncates 33.33 → 33
            (3, 2, 66),             // truncates 66.66 → 66
            (4, 1, 25),
            (10, 10, 100),                 // full: every seat blocked
            (10, 15, 100),                 // over: clamped to 100
            (1, usize::MAX, 100),          // over: u128 intermediate avoids overflow
            (usize::MAX, usize::MAX, 100), // max/max = exactly 100
            (usize::MAX, 1, 0),            // tiny fraction of max truncates to 0
        ];
        for (members, pending, expected) in cases {
            assert_eq!(
                blocked_ratio(members, pending),
                expected,
                "members={members} pending={pending}"
            );
        }
    }

    #[test]
    fn complete_ratio_is_an_exact_integer_percent() {
        // (members, pending, expected percent) — complement of pending,
        // truncated rather than rounded.
        let cases = [
            (0usize, 0usize, 0u32), // empty: no divide-by-zero
            (0, 7, 0),              // empty: no members form a ratio
            (10, 0, 100),           // none pending: everyone complete
            (10, 1, 90),            // partial
            (3, 1, 66),             // truncates 66.66 → 66
            (3, 2, 33),             // truncates 33.33 → 33
            (4, 1, 75),
            (10, 10, 0),                 // all pending: nobody complete
            (10, 15, 0),                 // over: saturates to 0, not an underflow
            (1, usize::MAX, 0),          // over: u128 intermediate avoids overflow
            (usize::MAX, usize::MAX, 0), // all pending at max = 0 complete
            (usize::MAX, 1, 99),         // one pending of max truncates 99.99 → 99
        ];
        for (members, pending, expected) in cases {
            assert_eq!(
                complete_ratio(members, pending),
                expected,
                "members={members} pending={pending}"
            );
        }
    }

    #[test]
    fn team_state_covers_every_boundary() {
        // (members, pending, expected label) — first matching branch wins.
        let cases = [
            (0usize, 0usize, "empty"), // empty wins even with nothing pending
            (0, 1, "empty"),           // empty wins over blocked/ready/active
            (0, 7, "empty"),
            (1, 0, "ready"),   // a lone member, none pending
            (1, 1, "blocked"), // pending == members
            (1, 2, "blocked"), // pending > members
            (5, 0, "ready"),
            (5, 1, "active"), // just below the blocked boundary
            (5, 4, "active"),
            (5, 5, "blocked"), // exactly at the boundary
            (5, 6, "blocked"), // just past it
        ];
        for (members, pending, expected) in cases {
            assert_eq!(
                team_state(members, pending),
                expected,
                "members={members} pending={pending}"
            );
        }
    }

    #[test]
    fn team_state_is_exact_at_usize_max() {
        // Only == and >= are used, so the extremes cannot overflow.
        let cases = [
            (0usize, usize::MAX, "empty"), // empty wins even at max pending
            (1, usize::MAX, "blocked"),    // max pending >= one member
            (usize::MAX, 0, "ready"),      // nothing pending, max members
            (usize::MAX, 1, "active"),     // one pending of max
            (usize::MAX, usize::MAX - 1, "active"), // just below the boundary
            (usize::MAX, usize::MAX, "blocked"), // pending == members at max
        ];
        for (members, pending, expected) in cases {
            assert_eq!(
                team_state(members, pending),
                expected,
                "members={members} pending={pending}"
            );
        }
    }

    #[test]
    fn team_state_label_composes_team_state_for_every_state() {
        // (members, pending, expected label) — one row per state, plus the
        // usize::MAX extremes. The label must equal team_state exactly.
        let cases = [
            (0usize, 0usize, "empty"),           // empty
            (0, usize::MAX, "empty"),            // empty wins even at max pending
            (1, 0, "ready"),                     // a lone member, none pending
            (usize::MAX, 0, "ready"),            // ready at max members
            (5, 2, "active"),                    // some pending, below the blocked boundary
            (usize::MAX, 1, "active"),           // active at max members
            (5, 5, "blocked"),                   // pending == members, at the boundary
            (5, 6, "blocked"),                   // pending > members
            (usize::MAX, usize::MAX, "blocked"), // pending == members at max
        ];
        for (members, pending, expected) in cases {
            assert_eq!(
                team_state_label(members, pending),
                expected,
                "members={members} pending={pending}"
            );
            assert_eq!(
                team_state_label(members, pending),
                team_state(members, pending),
                "label must compose team_state: members={members} pending={pending}"
            );
        }
    }

    #[test]
    fn ratio_label_covers_every_boundary() {
        // (ratio, expected label) — none at 0, full at 100, partial between
        // and beyond. The clamped ratio helpers never exceed 100, but the
        // label is total over u32: >100 is partial, not an error or a full.
        let cases = [
            (0u32, "none"),
            (1, "partial"),
            (49, "partial"),
            (50, "partial"),
            (99, "partial"),
            (100, "full"),
            (101, "partial"), // >100
            (u32::MAX, "partial"),
        ];
        for (ratio, expected) in cases {
            assert_eq!(ratio_label(ratio), expected, "ratio={ratio}");
        }
    }

    #[test]
    fn ratio_label_agrees_with_pending_and_complete_ratios() {
        // (members, pending, label of pending_ratio, label of complete_ratio)
        // — applying the label to each clamped ratio must match the ratio's
        // meaning, and pending/complete are complements at the boundaries.
        let cases = [
            (10usize, 0usize, "none", "full"), // none pending, everyone complete
            (10, 5, "partial", "partial"),     // half and half
            (10, 10, "full", "none"),          // all pending, nobody complete
            (0, 0, "none", "none"),            // empty team: both ratios are 0
            (4, 1, "partial", "partial"),      // 25% pending / 75% complete
        ];
        for (members, pending, pending_label, complete_label) in cases {
            assert_eq!(
                ratio_label(pending_ratio(members, pending)),
                pending_label,
                "members={members} pending={pending}"
            );
            assert_eq!(
                ratio_label(complete_ratio(members, pending)),
                complete_label,
                "members={members} pending={pending}"
            );
        }
    }

    #[test]
    fn render_ratio_summary_is_exact_for_empty_partial_full_and_over() {
        // (members, pending, expected) — label and percent both come from the
        // one clamped pending_ratio, so every row renders that same number.
        let cases = [
            (0usize, 0usize, "ratio: none (0%)"),           // empty
            (0, 7, "ratio: none (0%)"),                     // empty: pending alone
            (10, 0, "ratio: none (0%)"),                    // none pending
            (3, 1, "ratio: partial (33%)"),                 // partial, truncates
            (10, 5, "ratio: partial (50%)"),                // partial, half
            (10, 10, "ratio: full (100%)"),                 // full
            (10, 15, "ratio: full (100%)"),                 // over: clamped to 100
            (1, usize::MAX, "ratio: full (100%)"),          // over: u128 avoids overflow
            (usize::MAX, usize::MAX, "ratio: full (100%)"), // max/max = exactly 100
            (usize::MAX, 1, "ratio: none (0%)"),            // tiny fraction truncates to 0
        ];
        for (members, pending, expected) in cases {
            assert_eq!(
                render_ratio_summary(members, pending),
                expected,
                "members={members} pending={pending}"
            );
        }
    }

    #[test]
    fn render_ratio_summary_agrees_with_pending_ratio_and_ratio_label() {
        // For every pair, the rendered label and percent must be exactly the
        // ones the existing helpers produce — the summary adds no arithmetic.
        let cases = [
            (0usize, 0usize),
            (0, 7),
            (1, 0),
            (1, 1),
            (3, 1),
            (3, 2),
            (4, 1),
            (10, 5),
            (10, 10),
            (10, 15),
            (usize::MAX, 1),
            (usize::MAX, usize::MAX),
        ];
        for (members, pending) in cases {
            let percent = pending_ratio(members, pending);
            let expected = format!("ratio: {} ({}%)", ratio_label(percent), percent);
            assert_eq!(
                render_ratio_summary(members, pending),
                expected,
                "members={members} pending={pending}"
            );
        }
    }

    #[test]
    fn render_team_health_is_exact_for_all_four_states_and_usize_max() {
        // (members, pending, expected) — one row per state, plus the usize::MAX
        // extremes. The state label and percentage come from team_state_label
        // and pending_ratio, so every row renders exactly those two values.
        let cases = [
            (0usize, 0usize, "health: empty (0%)"),             // empty
            (0, 7, "health: empty (0%)"),                       // empty wins even with pending
            (0, usize::MAX, "health: empty (0%)"),              // empty at max pending
            (1, 0, "health: ready (0%)"),                       // ready
            (10, 0, "health: ready (0%)"),                      // ready, none pending
            (usize::MAX, 0, "health: ready (0%)"),              // ready at max members
            (5, 2, "health: active (40%)"),                     // active, truncates 40 exactly
            (10, 3, "health: active (30%)"),                    // active, another exact ratio
            (usize::MAX, 1, "health: active (0%)"), // active at max, tiny ratio truncates
            (5, 5, "health: blocked (100%)"),       // blocked at the boundary
            (5, 6, "health: blocked (100%)"),       // blocked past it, ratio clamped
            (1, usize::MAX, "health: blocked (100%)"), // blocked, u128 avoids overflow
            (usize::MAX, usize::MAX, "health: blocked (100%)"), // blocked at max, exactly full
        ];
        for (members, pending, expected) in cases {
            assert_eq!(
                render_team_health(members, pending),
                expected,
                "members={members} pending={pending}"
            );
        }
    }

    #[test]
    fn render_team_health_composes_team_state_label_and_pending_ratio() {
        // The health line adds no arithmetic or labels: for every pair it must
        // print exactly the canonical state label and the canonical ratio.
        let cases = [
            (0usize, 0usize),
            (0, 7),
            (0, usize::MAX),
            (1, 0),
            (10, 0),
            (usize::MAX, 0),
            (5, 2),
            (10, 3),
            (usize::MAX, 1),
            (5, 5),
            (5, 6),
            (1, usize::MAX),
            (usize::MAX, usize::MAX),
        ];
        for (members, pending) in cases {
            let expected = format!(
                "health: {} ({}%)",
                team_state_label(members, pending),
                pending_ratio(members, pending)
            );
            assert_eq!(
                render_team_health(members, pending),
                expected,
                "members={members} pending={pending}"
            );
        }
    }

    #[test]
    fn state_counts_on_an_empty_table_is_all_zeroes() {
        assert_eq!(state_counts(&[]), StateCounts::default());
        assert_eq!(
            state_counts(&[]),
            StateCounts {
                empty: 0,
                blocked: 0,
                ready: 0,
                active: 0,
            }
        );
    }

    #[test]
    fn state_counts_counts_each_state_exactly() {
        // (rows, expected tally) — one table row per state. A single-row table
        // increments exactly one counter and leaves the other three at 0.
        let cases: [(&[(usize, usize)], StateCounts); 4] = [
            (
                &[(0, 0)],
                StateCounts {
                    empty: 1,
                    blocked: 0,
                    ready: 0,
                    active: 0,
                },
            ),
            (
                &[(1, 0)],
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 1,
                    active: 0,
                },
            ),
            (
                &[(5, 2)],
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 0,
                    active: 1,
                },
            ),
            (
                &[(5, 5)],
                StateCounts {
                    empty: 0,
                    blocked: 1,
                    ready: 0,
                    active: 0,
                },
            ),
        ];
        for (rows, expected) in cases {
            assert_eq!(state_counts(rows), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn state_counts_counts_every_row_of_a_mixed_table() {
        // Rows span all four states, with repeats: the two ways a team can be
        // empty, and the boundary and over-boundary ways it can be blocked.
        let rows = [
            (0usize, 0usize), // empty
            (0, 7),           // empty wins over blocked
            (1, 0),           // ready
            (10, 0),          // ready
            (5, 2),           // active
            (usize::MAX, 1),  // active at max members
            (5, 5),           // blocked at the boundary
            (1, usize::MAX),  // blocked past it
            (5, 6),           // blocked past it
        ];
        let counts = state_counts(&rows);
        assert_eq!(
            counts,
            StateCounts {
                empty: 2,
                blocked: 3,
                ready: 2,
                active: 2,
            }
        );
        // The four counters partition the table: nothing is counted twice or
        // dropped. This test's counts are small, so the sum cannot overflow.
        assert_eq!(
            counts.empty + counts.blocked + counts.ready + counts.active,
            rows.len()
        );
    }

    #[test]
    fn state_counts_handles_usize_max_rows_without_overflow() {
        // (rows, expected tally) — every row carries an extreme value. The
        // classifier does no arithmetic and the counters saturate, so neither
        // the labels nor the tallies can overflow.
        let cases: [(&[(usize, usize)], StateCounts); 4] = [
            (
                &[(0, usize::MAX)],
                StateCounts {
                    empty: 1,
                    blocked: 0,
                    ready: 0,
                    active: 0,
                },
            ),
            (
                &[(usize::MAX, 0)],
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 1,
                    active: 0,
                },
            ),
            (
                &[(usize::MAX, 1)],
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 0,
                    active: 1,
                },
            ),
            (
                &[(usize::MAX, usize::MAX)],
                StateCounts {
                    empty: 0,
                    blocked: 1,
                    ready: 0,
                    active: 0,
                },
            ),
        ];
        for (rows, expected) in cases {
            assert_eq!(state_counts(rows), expected, "rows={rows:?}");
        }

        // A single table of extremes still partitions exactly.
        let counts = state_counts(&[
            (0, usize::MAX),
            (usize::MAX, 0),
            (usize::MAX, 1),
            (usize::MAX, usize::MAX),
            (usize::MAX, usize::MAX - 1),
        ]);
        assert_eq!(
            counts,
            StateCounts {
                empty: 1,
                blocked: 1,
                ready: 1,
                active: 2,
            }
        );
    }

    #[test]
    fn state_total_sums_the_four_fields_without_overflow() {
        // (counts, expected total) — chained saturating_add, so an extreme
        // field saturates to usize::MAX instead of wrapping to a small number.
        let cases: [(StateCounts, usize); 6] = [
            (StateCounts::default(), 0), // empty: all four fields zero
            (
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 0,
                    active: 0,
                },
                0,
            ),
            (
                StateCounts {
                    empty: 1,
                    blocked: 0,
                    ready: 0,
                    active: 0,
                },
                1,
            ), // a single field
            (
                StateCounts {
                    empty: 2,
                    blocked: 3,
                    ready: 2,
                    active: 2,
                },
                9,
            ), // mixed: all four fields, no extremes
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: 1,
                    ready: 1,
                    active: 1,
                },
                usize::MAX,
            ), // one max field saturates the total
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: usize::MAX,
                    ready: usize::MAX,
                    active: usize::MAX,
                },
                usize::MAX,
            ), // all max fields still saturate, never wrap
        ];
        for (counts, expected) in cases {
            assert_eq!(state_total(&counts), expected, "counts={counts:?}");
        }
    }

    #[test]
    fn state_total_composes_with_state_counts_for_a_real_tally() {
        // The four counters from a real tally partition the rows, so their
        // composed total is exactly the row count — the composition the helper
        // exists to provide, without re-deriving any label or count.
        let rows = [
            (0usize, 0usize),
            (0, 7),
            (1, 0),
            (10, 0),
            (5, 2),
            (usize::MAX, 1),
            (5, 5),
            (1, usize::MAX),
            (5, 6),
        ];
        let counts = state_counts(&rows);
        assert_eq!(state_total(&counts), rows.len());
        assert_eq!(
            state_total(&counts),
            counts.empty + counts.blocked + counts.ready + counts.active
        );
    }

    #[test]
    fn empty_share_is_an_exact_integer_percent() {
        // (counts, expected percent) — truncation, not rounding. `total` is
        // the saturated sum of the four disjoint fields; an empty tally is 0.
        let cases: [(StateCounts, u32); 7] = [
            (StateCounts::default(), 0), // empty tally: no divide-by-zero
            (
                StateCounts {
                    empty: 0,
                    blocked: 1,
                    ready: 0,
                    active: 0,
                },
                0,
            ), // one row, none empty
            (
                StateCounts {
                    empty: 2,
                    blocked: 3,
                    ready: 2,
                    active: 2,
                },
                22,
            ), // mixed: 2/9 truncates to 22
            (
                StateCounts {
                    empty: 1,
                    blocked: 1,
                    ready: 1,
                    active: 7,
                },
                10,
            ), // 1/10 is exactly 10
            (
                StateCounts {
                    empty: 5,
                    blocked: 0,
                    ready: 0,
                    active: 0,
                },
                100,
            ), // all empty
            (
                StateCounts {
                    empty: 1,
                    blocked: usize::MAX,
                    ready: 0,
                    active: 0,
                },
                0,
            ), // one of a saturated max: u128 avoids overflow, truncates to 0
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: usize::MAX,
                    ready: usize::MAX,
                    active: usize::MAX,
                },
                100,
            ), // usize::MAX fields: u128 avoids overflow, total saturates
        ];
        for (counts, expected) in cases {
            assert_eq!(empty_share(&counts), expected, "counts={counts:?}");
        }
    }

    #[test]
    fn empty_share_composes_state_total_and_empty_field() {
        // The share adds no arithmetic of its own: for every real tally it is
        // the empty field over that tally's state_total, truncated and clamped,
        // with the empty total defined as zero.
        let cases: [&[(usize, usize)]; 3] = [
            &[],
            &[(5, 5), (1, 0), (5, 2), (0, 7), (5, 6)],
            &[(usize::MAX, usize::MAX)],
        ];
        for rows in cases {
            let counts = state_counts(rows);
            let total = state_total(&counts);
            let expected = if total == 0 {
                0
            } else {
                ((counts.empty as u128) * 100 / (total as u128)).min(100) as u32
            };
            assert_eq!(empty_share(&counts), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn empty_label_is_exact_for_empty_mixed_and_all_empty() {
        // (counts, expected label) — none when the empty share is 0, partial
        // for 1–99, full at 100. An empty tally, a mixed tally, and an
        // all-empty tally each render exactly one of the three labels.
        let cases: [(StateCounts, &str); 3] = [
            (StateCounts::default(), "none"), // empty tally: empty share is 0
            (
                StateCounts {
                    empty: 2,
                    blocked: 3,
                    ready: 2,
                    active: 2,
                },
                "partial", // mixed: 2/9 truncates to 22%
            ),
            (
                StateCounts {
                    empty: 5,
                    blocked: 0,
                    ready: 0,
                    active: 0,
                },
                "full", // all empty: 5/5 is exactly 100%
            ),
        ];
        for (counts, expected) in cases {
            assert_eq!(empty_label(&counts), expected, "counts={counts:?}");
        }
    }

    #[test]
    fn blocked_share_is_an_exact_integer_percent() {
        // (counts, expected percent) — truncation, not rounding. `total` is
        // the saturated sum of the four disjoint fields; an empty tally is 0.
        let cases: [(StateCounts, u32); 7] = [
            (StateCounts::default(), 0), // empty tally: no divide-by-zero
            (
                StateCounts {
                    empty: 1,
                    blocked: 0,
                    ready: 0,
                    active: 0,
                },
                0,
            ), // one row, none blocked
            (
                StateCounts {
                    empty: 2,
                    blocked: 3,
                    ready: 2,
                    active: 2,
                },
                33,
            ), // mixed: 3/9 truncates to 33
            (
                StateCounts {
                    empty: 1,
                    blocked: 1,
                    ready: 1,
                    active: 7,
                },
                10,
            ), // 1/10 is exactly 10
            (
                StateCounts {
                    empty: 0,
                    blocked: 5,
                    ready: 0,
                    active: 0,
                },
                100,
            ), // all blocked
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: 1,
                    ready: 0,
                    active: 0,
                },
                0,
            ), // one of a saturated max: u128 avoids overflow, truncates to 0
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: usize::MAX,
                    ready: usize::MAX,
                    active: usize::MAX,
                },
                100,
            ), // usize::MAX fields: u128 avoids overflow, total saturates
        ];
        for (counts, expected) in cases {
            assert_eq!(blocked_share(&counts), expected, "counts={counts:?}");
        }
    }

    #[test]
    fn blocked_share_composes_state_total_and_blocked_field() {
        // The share adds no arithmetic of its own: for every real tally it is
        // the blocked field over that tally's state_total, truncated and
        // clamped, with the empty total defined as zero.
        let cases: [&[(usize, usize)]; 3] = [
            &[],
            &[(5, 5), (1, 0), (5, 2), (0, 7), (5, 6)],
            &[(usize::MAX, usize::MAX)],
        ];
        for rows in cases {
            let counts = state_counts(rows);
            let total = state_total(&counts);
            let expected = if total == 0 {
                0
            } else {
                ((counts.blocked as u128) * 100 / (total as u128)).min(100) as u32
            };
            assert_eq!(blocked_share(&counts), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn blocked_label_is_exact_for_empty_mixed_and_all_blocked() {
        // (counts, expected label) — none when the blocked share is 0, partial
        // for 1–99, full at 100. An empty tally, a mixed tally, and an
        // all-blocked tally each render exactly one of the three labels.
        let cases: [(StateCounts, &str); 3] = [
            (StateCounts::default(), "none"), // empty tally: blocked share is 0
            (
                StateCounts {
                    empty: 2,
                    blocked: 3,
                    ready: 2,
                    active: 2,
                },
                "partial", // mixed: 3/9 truncates to 33%
            ),
            (
                StateCounts {
                    empty: 0,
                    blocked: 5,
                    ready: 0,
                    active: 0,
                },
                "full", // all blocked: 5/5 is exactly 100%
            ),
        ];
        for (counts, expected) in cases {
            assert_eq!(blocked_label(&counts), expected, "counts={counts:?}");
        }
    }

    #[test]
    fn blocked_label_composes_blocked_share_and_ratio_label() {
        // The label adds no arithmetic or classification: for every tally it
        // must be exactly ratio_label(blocked_share(&counts)). Covers the empty
        // tally, the truncation boundary, a mixed table, and the usize::MAX
        // extremes, all of which the two delegates handle.
        let cases: [&[(usize, usize)]; 5] = [
            &[],
            &[(5, 5)],
            &[(5, 5), (1, 0), (5, 2), (0, 7), (5, 6)],
            &[(usize::MAX, usize::MAX)],
            &[(0, usize::MAX), (usize::MAX, 0)],
        ];
        for rows in cases {
            let counts = state_counts(rows);
            let expected = ratio_label(blocked_share(&counts));
            assert_eq!(blocked_label(&counts), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn ready_share_is_an_exact_integer_percent() {
        // (counts, expected percent) — truncation, not rounding. `total` is
        // the saturated sum of the four disjoint fields; an empty tally is 0.
        let cases: [(StateCounts, u32); 7] = [
            (StateCounts::default(), 0), // empty tally: no divide-by-zero
            (
                StateCounts {
                    empty: 1,
                    blocked: 0,
                    ready: 0,
                    active: 0,
                },
                0,
            ), // one row, none ready
            (
                StateCounts {
                    empty: 2,
                    blocked: 3,
                    ready: 2,
                    active: 2,
                },
                22,
            ), // mixed: 2/9 truncates to 22
            (
                StateCounts {
                    empty: 1,
                    blocked: 1,
                    ready: 1,
                    active: 7,
                },
                10,
            ), // 1/10 is exactly 10
            (
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 5,
                    active: 0,
                },
                100,
            ), // all ready
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: 0,
                    ready: 1,
                    active: 0,
                },
                0,
            ), // one of a saturated max: u128 avoids overflow, truncates to 0
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: usize::MAX,
                    ready: usize::MAX,
                    active: usize::MAX,
                },
                100,
            ), // usize::MAX fields: u128 avoids overflow, total saturates
        ];
        for (counts, expected) in cases {
            assert_eq!(ready_share(&counts), expected, "counts={counts:?}");
        }
    }

    #[test]
    fn ready_share_composes_state_total_and_ready_field() {
        // The share adds no arithmetic of its own: for every real tally it is
        // the ready field over that tally's state_total, truncated and clamped,
        // with the empty total defined as zero.
        let cases: [&[(usize, usize)]; 3] = [
            &[],
            &[(5, 5), (1, 0), (5, 2), (0, 7), (5, 6)],
            &[(usize::MAX, usize::MAX)],
        ];
        for rows in cases {
            let counts = state_counts(rows);
            let total = state_total(&counts);
            let expected = if total == 0 {
                0
            } else {
                ((counts.ready as u128) * 100 / (total as u128)).min(100) as u32
            };
            assert_eq!(ready_share(&counts), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn ready_label_is_exact_for_empty_mixed_and_all_ready() {
        // (counts, expected label) — none when the ready share is 0, partial
        // for 1–99, full at 100. An empty tally, a mixed tally, and an
        // all-ready tally each render exactly one of the three labels.
        let cases: [(StateCounts, &str); 3] = [
            (StateCounts::default(), "none"), // empty tally: ready share is 0
            (
                StateCounts {
                    empty: 2,
                    blocked: 3,
                    ready: 2,
                    active: 2,
                },
                "partial", // mixed: 2/9 truncates to 22%
            ),
            (
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 5,
                    active: 0,
                },
                "full", // all ready: 5/5 is exactly 100%
            ),
        ];
        for (counts, expected) in cases {
            assert_eq!(ready_label(&counts), expected, "counts={counts:?}");
        }
    }

    #[test]
    fn ready_label_composes_ready_share_and_ratio_label() {
        // The label adds no arithmetic or classification: for every tally it
        // must be exactly ratio_label(ready_share(&counts)). Covers the empty
        // tally, the truncation boundary, a mixed table, and the usize::MAX
        // extremes, all of which the two delegates handle.
        let cases: [&[(usize, usize)]; 5] = [
            &[],
            &[(1, 0)],
            &[(5, 5), (1, 0), (5, 2), (0, 7), (5, 6)],
            &[(usize::MAX, usize::MAX)],
            &[(0, usize::MAX), (usize::MAX, 0)],
        ];
        for rows in cases {
            let counts = state_counts(rows);
            let expected = ratio_label(ready_share(&counts));
            assert_eq!(ready_label(&counts), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn active_share_is_an_exact_integer_percent() {
        // (counts, expected percent) — truncation, not rounding. `total` is
        // the saturated sum of the four disjoint fields; an empty tally is 0.
        let cases: [(StateCounts, u32); 7] = [
            (StateCounts::default(), 0), // empty tally: no divide-by-zero
            (
                StateCounts {
                    empty: 1,
                    blocked: 0,
                    ready: 0,
                    active: 0,
                },
                0,
            ), // one row, none active
            (
                StateCounts {
                    empty: 2,
                    blocked: 3,
                    ready: 2,
                    active: 2,
                },
                22,
            ), // mixed: 2/9 truncates to 22
            (
                StateCounts {
                    empty: 1,
                    blocked: 1,
                    ready: 7,
                    active: 1,
                },
                10,
            ), // 1/10 is exactly 10
            (
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 0,
                    active: 5,
                },
                100,
            ), // all active
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: 0,
                    ready: 0,
                    active: 1,
                },
                0,
            ), // one of a saturated max: u128 avoids overflow, truncates to 0
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: usize::MAX,
                    ready: usize::MAX,
                    active: usize::MAX,
                },
                100,
            ), // usize::MAX fields: u128 avoids overflow, total saturates
        ];
        for (counts, expected) in cases {
            assert_eq!(active_share(&counts), expected, "counts={counts:?}");
        }
    }

    #[test]
    fn active_share_composes_state_total_and_active_field() {
        // The share adds no arithmetic of its own: for every real tally it is
        // the active field over that tally's state_total, truncated and clamped,
        // with the empty total defined as zero.
        let cases: [&[(usize, usize)]; 3] = [
            &[],
            &[(5, 5), (1, 0), (5, 2), (0, 7), (5, 6)],
            &[(usize::MAX, usize::MAX)],
        ];
        for rows in cases {
            let counts = state_counts(rows);
            let total = state_total(&counts);
            let expected = if total == 0 {
                0
            } else {
                ((counts.active as u128) * 100 / (total as u128)).min(100) as u32
            };
            assert_eq!(active_share(&counts), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn active_label_is_exact_for_empty_mixed_and_all_active() {
        // (counts, expected label) — none when the active share is 0, partial
        // for 1–99, full at 100. An empty tally, a mixed tally, and an
        // all-active tally each render exactly one of the three labels.
        let cases: [(StateCounts, &str); 3] = [
            (StateCounts::default(), "none"), // empty tally: active share is 0
            (
                StateCounts {
                    empty: 2,
                    blocked: 3,
                    ready: 2,
                    active: 2,
                },
                "partial", // mixed: 2/9 truncates to 22%
            ),
            (
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 0,
                    active: 5,
                },
                "full", // all active: 5/5 is exactly 100%
            ),
        ];
        for (counts, expected) in cases {
            assert_eq!(active_label(&counts), expected, "counts={counts:?}");
        }
    }

    #[test]
    fn active_label_composes_active_share_and_ratio_label() {
        // The label adds no arithmetic or classification: for every tally it
        // must be exactly ratio_label(active_share(&counts)). Covers the empty
        // tally, the truncation boundary, a mixed table, and the usize::MAX
        // extremes, all of which the two delegates handle.
        let cases: [&[(usize, usize)]; 5] = [
            &[],
            &[(5, 2)],
            &[(5, 5), (1, 0), (5, 2), (0, 7), (5, 6)],
            &[(usize::MAX, usize::MAX)],
            &[(0, usize::MAX), (usize::MAX, 0)],
        ];
        for rows in cases {
            let counts = state_counts(rows);
            let expected = ratio_label(active_share(&counts));
            assert_eq!(active_label(&counts), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn share_summary_is_exact_for_empty_mixed_each_state_and_usize_max() {
        // (counts, expected line) — blocked/ready/active/empty order. Each
        // percentage comes from its one share helper, so every row renders
        // exactly those four truncated-and-clamped values.
        let cases: [(StateCounts, &str); 8] = [
            (
                StateCounts::default(),
                "blocked=0% ready=0% active=0% empty=0%",
            ), // empty tally: no divide-by-zero
            (
                StateCounts {
                    empty: 0,
                    blocked: 5,
                    ready: 0,
                    active: 0,
                },
                "blocked=100% ready=0% active=0% empty=0%",
            ), // all blocked
            (
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 5,
                    active: 0,
                },
                "blocked=0% ready=100% active=0% empty=0%",
            ), // all ready
            (
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 0,
                    active: 5,
                },
                "blocked=0% ready=0% active=100% empty=0%",
            ), // all active
            (
                StateCounts {
                    empty: 5,
                    blocked: 0,
                    ready: 0,
                    active: 0,
                },
                "blocked=0% ready=0% active=0% empty=100%",
            ), // all empty
            (
                StateCounts {
                    empty: 2,
                    blocked: 3,
                    ready: 2,
                    active: 2,
                },
                "blocked=33% ready=22% active=22% empty=22%",
            ), // mixed: 3/9=33, 2/9=22, truncation not rounding
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: usize::MAX,
                    ready: usize::MAX,
                    active: usize::MAX,
                },
                "blocked=100% ready=100% active=100% empty=100%",
            ), // usize::MAX fields: u128 avoids overflow, total saturates
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: 1,
                    ready: 0,
                    active: 0,
                },
                "blocked=0% ready=0% active=0% empty=100%",
            ), // one of a saturated max: u128 avoids overflow, truncates to 0
        ];
        for (counts, expected) in cases {
            assert_eq!(share_summary(&counts), expected, "counts={counts:?}");
        }
    }

    #[test]
    fn share_summary_composes_the_four_share_helpers() {
        // The summary adds no arithmetic: for every tally it must print exactly
        // the four values from the share helpers, on one line with no newline.
        let cases: [&[(usize, usize)]; 4] = [
            &[],
            &[(5, 5), (1, 0), (5, 2), (0, 7), (5, 6)],
            &[(usize::MAX, usize::MAX)],
            &[
                (0, usize::MAX),
                (usize::MAX, 0),
                (usize::MAX, 1),
                (usize::MAX, usize::MAX),
            ],
        ];
        for rows in cases {
            let counts = state_counts(rows);
            let expected = format!(
                "blocked={}% ready={}% active={}% empty={}%",
                blocked_share(&counts),
                ready_share(&counts),
                active_share(&counts),
                empty_share(&counts)
            );
            let text = share_summary(&counts);
            assert_eq!(text, expected, "rows={rows:?}");
            assert_eq!(text.lines().count(), 1, "exactly one line: {text}");
            assert!(!text.contains('\n'), "{text}");
        }
    }

    #[test]
    fn render_share_summary_is_exact_for_empty_mixed_each_state_and_usize_max() {
        // (counts, expected line) — the canonical share line with a `share: `
        // prefix. Empty, all-one-state, mixed, and usize::MAX tallies all render
        // exactly the four values from share_summary and nothing else.
        let cases: [(StateCounts, &str); 8] = [
            (
                StateCounts::default(),
                "share: blocked=0% ready=0% active=0% empty=0%",
            ), // empty tally: no divide-by-zero
            (
                StateCounts {
                    empty: 0,
                    blocked: 5,
                    ready: 0,
                    active: 0,
                },
                "share: blocked=100% ready=0% active=0% empty=0%",
            ), // all blocked
            (
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 5,
                    active: 0,
                },
                "share: blocked=0% ready=100% active=0% empty=0%",
            ), // all ready
            (
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 0,
                    active: 5,
                },
                "share: blocked=0% ready=0% active=100% empty=0%",
            ), // all active
            (
                StateCounts {
                    empty: 5,
                    blocked: 0,
                    ready: 0,
                    active: 0,
                },
                "share: blocked=0% ready=0% active=0% empty=100%",
            ), // all empty
            (
                StateCounts {
                    empty: 2,
                    blocked: 3,
                    ready: 2,
                    active: 2,
                },
                "share: blocked=33% ready=22% active=22% empty=22%",
            ), // mixed: 3/9=33, 2/9=22, truncation not rounding
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: usize::MAX,
                    ready: usize::MAX,
                    active: usize::MAX,
                },
                "share: blocked=100% ready=100% active=100% empty=100%",
            ), // usize::MAX fields: u128 avoids overflow, total saturates
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: 1,
                    ready: 0,
                    active: 0,
                },
                "share: blocked=0% ready=0% active=0% empty=100%",
            ), // one of a saturated max: u128 avoids overflow, truncates to 0
        ];
        for (counts, expected) in cases {
            assert_eq!(render_share_summary(&counts), expected, "counts={counts:?}");
        }
    }

    #[test]
    fn render_share_summary_adds_only_a_prefix_to_share_summary() {
        // The rendered line adds no arithmetic or labels: for every tally it is
        // exactly `share: ` followed by share_summary, on one line with no
        // newline.
        let cases: [&[(usize, usize)]; 4] = [
            &[],
            &[(5, 5), (1, 0), (5, 2), (0, 7), (5, 6)],
            &[(usize::MAX, usize::MAX)],
            &[
                (0, usize::MAX),
                (usize::MAX, 0),
                (usize::MAX, 1),
                (usize::MAX, usize::MAX),
            ],
        ];
        for rows in cases {
            let counts = state_counts(rows);
            let expected = format!("share: {}", share_summary(&counts));
            let text = render_share_summary(&counts);
            assert_eq!(text, expected, "rows={rows:?}");
            assert_eq!(text.lines().count(), 1, "exactly one line: {text}");
            assert!(!text.contains('\n'), "{text}");
        }
    }

    #[test]
    fn state_rows_summary_is_exact_for_empty_mixed_each_state_and_usize_max() {
        // (rows, expected line) — total first, then the four disjoint state
        // counts in the same order as StateCounts. Every number comes from
        // state_counts/state_total, so the line renders exactly those tallies.
        let cases: [(&[(usize, usize)], &str); 7] = [
            (&[], "total=0 empty=0 blocked=0 ready=0 active=0"), // empty table
            (&[(0, 0)], "total=1 empty=1 blocked=0 ready=0 active=0"), // empty state
            (&[(5, 5)], "total=1 empty=0 blocked=1 ready=0 active=0"), // blocked state
            (&[(1, 0)], "total=1 empty=0 blocked=0 ready=1 active=0"), // ready state
            (&[(5, 2)], "total=1 empty=0 blocked=0 ready=0 active=1"), // active state
            (
                &[
                    (0usize, 0usize),
                    (0, 7),
                    (1, 0),
                    (10, 0),
                    (5, 2),
                    (usize::MAX, 1),
                    (5, 5),
                    (1, usize::MAX),
                    (5, 6),
                ],
                "total=9 empty=2 blocked=3 ready=2 active=2",
            ), // mixed: every state, with repeats
            (
                &[
                    (0usize, usize::MAX),
                    (usize::MAX, 0),
                    (usize::MAX, 1),
                    (usize::MAX, usize::MAX),
                    (usize::MAX, usize::MAX - 1),
                ],
                "total=5 empty=1 blocked=1 ready=1 active=2",
            ), // usize::MAX rows: no overflow, exact partition
        ];
        for (rows, expected) in cases {
            assert_eq!(state_rows_summary(rows), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn state_rows_summary_composes_state_counts_and_state_total() {
        // The summary adds no arithmetic or labels: for every table it must
        // print exactly the tally from state_counts and that tally's total,
        // on one line with no trailing newline.
        let cases: [&[(usize, usize)]; 5] = [
            &[],
            &[(0, 0)],
            &[(5, 5), (1, 0), (5, 2)],
            &[(usize::MAX, usize::MAX)],
            &[
                (0usize, 0usize),
                (0, 7),
                (1, 0),
                (10, 0),
                (5, 2),
                (usize::MAX, 1),
                (5, 5),
                (1, usize::MAX),
                (5, 6),
            ],
        ];
        for rows in cases {
            let counts = state_counts(rows);
            let expected = format!(
                "total={} empty={} blocked={} ready={} active={}",
                state_total(&counts),
                counts.empty,
                counts.blocked,
                counts.ready,
                counts.active
            );
            let text = state_rows_summary(rows);
            assert_eq!(text, expected, "rows={rows:?}");
            assert_eq!(text.lines().count(), 1, "exactly one line: {text}");
            assert!(!text.contains('\n'), "{text}");
        }
    }

    #[test]
    fn state_label_set_is_exact_for_empty_all_one_state_mixed_and_usize_max() {
        // (counts, expected distinct labels) — blocked/ready/active/empty order,
        // first occurrence kept. Each label is one of none/partial/full, straight
        // from the four label helpers; this helper adds no label of its own.
        let cases: [(StateCounts, &[&str]); 9] = [
            (StateCounts::default(), &["none"]), // empty tally: all four shares are 0
            (
                StateCounts {
                    empty: 0,
                    blocked: 5,
                    ready: 0,
                    active: 0,
                },
                &["full", "none"], // all blocked: blocked is first in the fixed order
            ),
            (
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 5,
                    active: 0,
                },
                &["none", "full"], // all ready: only ready is full
            ),
            (
                StateCounts {
                    empty: 0,
                    blocked: 0,
                    ready: 0,
                    active: 5,
                },
                &["none", "full"], // all active: only active is full
            ),
            (
                StateCounts {
                    empty: 5,
                    blocked: 0,
                    ready: 0,
                    active: 0,
                },
                &["none", "full"], // all empty: empty is last in the fixed order
            ),
            (
                StateCounts {
                    empty: 2,
                    blocked: 3,
                    ready: 2,
                    active: 2,
                },
                &["partial"], // mixed 2/9 and 3/9: every share is partial
            ),
            (
                StateCounts {
                    empty: 0,
                    blocked: 3,
                    ready: 3,
                    active: 0,
                },
                &["partial", "none"], // mixed: partial states first, zero states after
            ),
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: usize::MAX,
                    ready: usize::MAX,
                    active: usize::MAX,
                },
                &["full"], // all usize::MAX: total saturates, every share is 100
            ),
            (
                StateCounts {
                    empty: usize::MAX,
                    blocked: 1,
                    ready: 0,
                    active: 0,
                },
                &["none", "full"], // saturated max: tiny blocked is none, empty is full
            ),
        ];
        for (counts, expected) in cases {
            assert_eq!(state_label_set(&counts), expected, "counts={counts:?}");
        }
    }

    #[test]
    fn state_label_set_is_a_deduplicated_composition_of_the_four_label_helpers() {
        // For every tally the set is exactly the first-occurrence dedup of
        // blocked_label/ready_label/active_label/empty_label in that order: no
        // label is invented, none is dropped, and none repeats.
        let cases: [&[(usize, usize)]; 5] = [
            &[],
            &[(5, 5)],
            &[(5, 5), (1, 0), (5, 2), (0, 7), (5, 6)],
            &[(usize::MAX, usize::MAX)],
            &[(0, usize::MAX), (usize::MAX, 0), (usize::MAX, 1)],
        ];
        for rows in cases {
            let counts = state_counts(rows);
            let mut expected: Vec<&'static str> = Vec::new();
            for label in [
                blocked_label(&counts),
                ready_label(&counts),
                active_label(&counts),
                empty_label(&counts),
            ] {
                if !expected.contains(&label) {
                    expected.push(label);
                }
            }
            let labels = state_label_set(&counts);
            assert_eq!(labels, expected, "rows={rows:?}");
            // Every emitted label is one the ratio label helper can produce.
            for label in &labels {
                assert!(
                    matches!(*label, "none" | "partial" | "full"),
                    "no new labels: {label}"
                );
            }
            // Distinct: no label appears twice.
            for (i, label) in labels.iter().enumerate() {
                assert!(!labels[..i].contains(label), "duplicate label: {label}");
            }
        }
    }

    #[test]
    fn the_team_vault_note_names_the_local_path_and_says_local_only() {
        let text = team_vault_note_for_home(std::path::Path::new("/home/dev/.memnoth"));
        assert!(text.contains("teams"), "{text}");
        assert!(text.contains("local-only"), "{text}");
        assert!(text.contains("not wired"), "{text}");
        assert!(text.contains("plaintext team belief projection"), "{text}");
        assert!(text.contains("not the encrypted org snapshot"), "{text}");
    }

    fn member(email: &str, org_role: &str) -> TeamMember {
        TeamMember {
            user_id: "6f1c2b7a-0000-4000-8000-000000000009".into(),
            email: email.into(),
            name: "Dev Example".into(),
            org_role: org_role.into(),
        }
    }

    #[test]
    fn an_empty_list_says_how_to_make_one() {
        let text = render_teams(&TeamsResponse {
            teams: vec![],
            demo: false,
        });
        assert!(text.contains("No teams in this org yet"), "{text}");
        assert!(text.contains("mn teams create"), "{text}");
        assert!(text.contains("/app/teams"), "{text}");
        assert!(!text.contains("Teams (0)"), "{text}");
    }

    #[test]
    fn a_row_carries_the_id_and_the_callers_markers() {
        let mut mine = team("platform", 3, 2);
        mine.is_member = true;
        mine.can_manage = true;

        let text = render_teams(&TeamsResponse {
            teams: vec![mine, team("design", 1, 0)],
            demo: false,
        });

        assert!(text.contains("Teams (2)"), "{text}");
        assert!(text.contains("platform"), "{text}");
        assert!(
            text.contains("id 4f2a9c10-0000-4000-8000-000000000003"),
            "every other command takes the id: {text}"
        );
        assert!(
            text.contains("3 member(s) · 2 project(s) · yours · can manage"),
            "{text}"
        );
        // The team the caller is not in must not borrow the markers.
        let design = text.find("design").expect("design row");
        assert!(
            !text[design..].contains("yours"),
            "markers belong to their own row: {text}"
        );
    }

    #[test]
    fn a_team_with_no_members_or_projects_states_both_rather_than_printing_headings() {
        let detail = TeamDetail {
            team: team("platform", 0, 0),
            members: vec![],
            projects: vec![],
            can_manage: false,
        };
        let text = render_detail(&detail);

        assert!(text.contains("Members: 0   Projects: 0"), "{text}");
        assert!(text.contains("none yet"), "{text}");
        assert!(
            text.contains("a team reaches a project only through a grant"),
            "{text}"
        );
        assert!(text.contains("cannot change the team"), "{text}");
    }

    #[test]
    fn the_detail_names_each_project_and_its_grant_level() {
        let detail = TeamDetail {
            team: team("platform", 1, 1),
            members: vec![member("dev@example.com", "developer")],
            projects: vec![TeamProject {
                id: "proj-1".into(),
                name: "payments".into(),
                level: "writer".into(),
            }],
            can_manage: true,
        };
        let text = render_detail(&detail);

        assert!(text.contains("payments (writer)"), "{text}");
        assert!(
            text.contains("dev@example.com  org role developer"),
            "{text}"
        );
        assert!(text.contains("can change the team"), "{text}");
        // The org role is not the team's permission: the server's answer decides.
        assert!(!text.contains("cannot change the team"), "{text}");
    }

    fn a_space(name: &str) -> ProjectSpace {
        ProjectSpace::new("space-1", name, "platform").expect("valid space")
    }

    #[test]
    fn a_new_space_trims_its_names_and_starts_empty() {
        let space =
            ProjectSpace::new(" space-1 ", " payments ", " platform ").expect("valid space");
        assert_eq!(space.id, "space-1");
        assert_eq!(space.name, "payments");
        assert_eq!(space.owner_team, "platform");
        assert!(space.project_refs.is_empty());
        space.validate().expect("a fresh space is valid");
    }

    #[test]
    fn a_space_rejects_an_empty_id_name_or_owner_team() {
        let cases = [
            ("", "payments", "platform"),
            ("space-1", "  ", "platform"),
            ("space-1", "payments", ""),
        ];
        for (id, name, owner_team) in cases {
            assert!(
                ProjectSpace::new(id, name, owner_team).is_err(),
                "{id} / {name} / {owner_team}"
            );
        }
    }

    #[test]
    fn a_space_name_must_be_one_path_component() {
        for name in ["a/b", "a\\b", "..", ".", "../payments"] {
            assert!(
                ProjectSpace::new("space-1", name, "platform").is_err(),
                "{name}"
            );
        }
        // The owner team is a directory segment too.
        assert!(ProjectSpace::new("space-1", "payments", "../platform").is_err());
    }

    #[test]
    fn adding_a_project_is_idempotent() {
        let mut space = a_space("payments");
        assert!(space.add_project("proj-1").expect("add"));
        assert!(!space.add_project("proj-1").expect("re-add"));
        assert!(!space.add_project(" proj-1 ").expect("re-add trimmed"));
        assert_eq!(space.project_refs, vec!["proj-1".to_string()]);
        assert!(space.has_project("proj-1"));
        assert!(space.add_project("proj-2").expect("add second"));
        assert_eq!(space.project_refs.len(), 2);
        assert!(space.add_project("").is_err());
        assert!(space.add_project("  ").is_err());
        assert_eq!(space.project_refs.len(), 2, "a refused add changes nothing");
    }

    #[test]
    fn removing_a_project_is_idempotent() {
        let mut space = a_space("payments");
        space.add_project("proj-1").expect("add");
        space.add_project("proj-2").expect("add");
        assert!(space.remove_project("proj-1"));
        assert!(!space.remove_project("proj-1"), "already gone");
        assert!(!space.remove_project(" proj-1 "));
        assert!(!space.remove_project("proj-absent"));
        assert_eq!(space.project_refs, vec!["proj-2".to_string()]);
        assert!(!space.has_project("proj-1"));
    }

    #[test]
    fn validate_catches_duplicate_or_empty_project_refs() {
        let mut space = a_space("payments");
        space.project_refs = vec!["proj-1".into(), " proj-1 ".into()];
        assert!(space.validate().is_err(), "duplicates, trimmed or not");
        space.project_refs = vec!["  ".into()];
        assert!(space.validate().is_err(), "empty once trimmed");
    }

    #[test]
    fn the_space_vault_nests_under_its_owner_teams_vault_dir() {
        let home = std::path::Path::new("/home/dev/.memnoth");
        let space = a_space("payments");
        let path = space.vault_path(home).expect("valid space");
        assert_eq!(
            path,
            home.join("teams")
                .join("platform")
                .join("spaces")
                .join("payments")
                .join("vault.db")
        );
        // Beside the team's own vault, not instead of it: the team path is
        // the existing one, unchanged.
        let team_vault = home.join("teams").join("platform").join("vault.db");
        assert_ne!(path, team_vault);
        assert_eq!(
            path.parent().expect("parent"),
            team_vault
                .parent()
                .expect("parent")
                .join("spaces")
                .join("payments")
        );
    }

    #[test]
    fn a_space_with_an_escaping_name_has_no_vault_path() {
        let mut space = a_space("payments");
        space.name = "../escape".into();
        assert!(
            space
                .vault_path(std::path::Path::new("/home/dev/.memnoth"))
                .is_err()
        );
    }

    #[test]
    fn a_saved_space_loads_back_from_a_temp_home() {
        let home = tempfile::tempdir().expect("temp home");
        let mut space = a_space("payments");
        space.add_project("proj-1").expect("add");
        space.add_project("proj-2").expect("add");

        let path = save_space(home.path(), &space).expect("save");
        assert_eq!(
            path,
            home.path()
                .join("teams")
                .join("platform")
                .join("spaces")
                .join("payments")
                .join("space.json")
        );
        assert!(path.is_file());

        // Saving again replaces the file through the same temp-then-rename.
        space.add_project("proj-3").expect("add third");
        save_space(home.path(), &space).expect("re-save");

        let loaded = load_space(home.path(), "platform", "payments").expect("load");
        assert_eq!(loaded, space);

        // The rename leaves nothing behind beside the space file itself.
        let dir = path.parent().expect("space dir");
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("read space dir")
            .map(|entry| {
                entry
                    .expect("dir entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        assert_eq!(names, vec!["space.json".to_string()]);
    }

    #[test]
    fn a_space_with_a_traversal_name_is_refused_and_writes_nothing() {
        let home = tempfile::tempdir().expect("temp home");
        let mut space = a_space("payments");
        space.name = "../escape".into();
        assert!(save_space(home.path(), &space).is_err());
        assert!(
            !home.path().join("teams").exists(),
            "validation runs before any directory is created"
        );
        // Loading or listing by a traversal name is refused the same way.
        assert!(load_space(home.path(), "platform", "../escape").is_err());
        assert!(list_spaces(home.path(), "../platform").is_err());
    }

    #[test]
    fn list_spaces_is_sorted_by_name_and_empty_before_any_save() {
        let home = tempfile::tempdir().expect("temp home");
        assert!(
            list_spaces(home.path(), "platform")
                .expect("a missing spaces dir is an empty list")
                .is_empty()
        );
        for name in ["zeta", "alpha", "mid"] {
            save_space(home.path(), &a_space(name)).expect("save");
        }
        let names: Vec<String> = list_spaces(home.path(), "platform")
            .expect("list")
            .into_iter()
            .map(|space| space.name)
            .collect();
        assert_eq!(
            names,
            vec!["alpha".to_string(), "mid".to_string(), "zeta".to_string()]
        );
    }

    // ── removing a member asks first ────────────────────────────────────────

    /// A context with no plane behind it. The cancellation and dry-run paths
    /// must answer without reading config, a credential or the network.
    fn scratch_context(dir: &std::path::Path) -> AppContext {
        let home = dir.join(".memnoth");
        std::fs::create_dir_all(&home).unwrap();
        AppContext {
            root: dir.to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: true,
            home: home.clone(),
            vault_path: home.join("vault.db"),
            namespace: "default".into(),
            graph_path: home.join("graph.db"),
            sessions_dir: dir.join("sessions"),
            config_path: dir.join("config.toml"),
            config: crate::context::Config::default(),
            json: true,
            quiet: true,
            progress_tx: None,
            exe_path: std::path::PathBuf::from("memnoth"),
        }
    }

    fn removal_args(yes: bool, dry_run: bool) -> crate::cli::TeamsRemoveMemberArgs {
        crate::cli::TeamsRemoveMemberArgs {
            id: "11111111-1111-4111-8111-111111111111".into(),
            user_id: "22222222-2222-4222-8222-222222222222".into(),
            yes,
            dry_run,
            json: true,
        }
    }

    #[test]
    fn removing_a_team_member_asks_and_a_no_answer_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = scratch_context(dir.path());

        let outcome = remove_member_with(&ctx, &removal_args(false, false), |prompt, yes| {
            assert!(!yes, "the question must not assume the answer");
            assert!(
                prompt.contains("11111111-1111-4111-8111-111111111111"),
                "{prompt}"
            );
            assert!(
                prompt.contains("22222222-2222-4222-8222-222222222222"),
                "{prompt}"
            );
            assert!(
                prompt.contains("untouched"),
                "the consequence is missing: {prompt}"
            );
            Ok(false)
        })
        .expect("cancelling is not an error");

        assert_eq!(outcome.command, "teams.remove_member");
        assert_eq!(outcome.exit_code, 0);
        assert_eq!(outcome.data["cancelled"], true);
        assert!(outcome.text.contains("Cancelled"), "{}", outcome.text);
    }

    #[test]
    fn a_team_removal_refusal_is_usage_and_names_the_flag() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = scratch_context(dir.path());

        let error = remove_member_with(&ctx, &removal_args(false, false), |_, _| {
            Err(crate::output::ErrorOutcome::usage(
                "cannot ask for confirmation: stdin is not a terminal",
            )
            .with_fix("re-run with --yes if this is deliberate"))
        })
        .expect_err("a refusal is an error so the exit code is 2");

        let error = crate::output::ErrorOutcome::from_anyhow(&error);
        assert_eq!(error.code, 2);
        assert!(
            error
                .fix
                .as_deref()
                .is_some_and(|fix| fix.contains("--yes")),
            "{error:?}"
        );
    }

    #[test]
    fn a_team_removal_dry_run_names_both_ids_and_says_nothing_happened() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = scratch_context(dir.path());

        let outcome = remove_member_with(&ctx, &removal_args(false, true), |_, _| {
            panic!("a dry run must not ask for confirmation")
        })
        .expect("a dry run succeeds");

        assert_eq!(outcome.data["dry_run"], true);
        assert_eq!(outcome.data["would_remove"], true);
        assert_eq!(
            outcome.data["user_id"],
            "22222222-2222-4222-8222-222222222222"
        );
        assert!(
            outcome.text.contains("Nothing was removed"),
            "{}",
            outcome.text
        );
        assert!(
            outcome
                .text
                .contains("11111111-1111-4111-8111-111111111111")
                && outcome
                    .text
                    .contains("22222222-2222-4222-8222-222222222222"),
            "the target is not named: {}",
            outcome.text
        );
    }
}
