//! `mn projects` — the org's projects, as the console lists them.
//!
//! A project is the org-scoped container a session is filed under; the console
//! has a page for creating, renaming and deleting them, and until now the CLI
//! could only point at that page. The five read and write verbs speak the same
//! routes (`/api/v1/projects`, `/api/v1/projects/{id}`) so the two surfaces
//! cannot disagree about what a project is.
//!
//! `use` is the one that is not about the org's list but about this machine:
//! it stores the project id in `config.toml`, which is what every session row
//! reads when it is reported. Without it a session lands in the console's
//! unassigned queue, where someone has to file it by hand after the work is done.
//!
//! Two choices worth naming:
//!
//! * **The id is always printed.** Every other verb here takes an id, and a list
//!   that showed only names would make the reader go back to the console to find
//!   one.
//! * **A project is never looked up by name.** Names are not unique on the
//!   server, so resolving one locally could delete the wrong project. `delete`
//!   and `rename` take the id the list printed.
//!
//! Rename and delete name the project in their prompt, but a failed lookup is not
//! fatal: the label is decoration, the write is the operation.

use anyhow::Result;
use serde_json::json;

use crate::AppContext;
use crate::cloud::signed_in_client;
use crate::output::{Outcome, confirm};
use memnoth_cloud_client::{
    AccessPerson, AccessTeam, ProjectAccess, ProjectInfo, ProjectsResponse,
};

/// Execute a `mn projects` subcommand.
pub fn run(ctx: &AppContext, args: &crate::cli::ProjectsArgs) -> Result<Outcome> {
    match &args.action {
        crate::cli::ProjectsCommand::List(_) => list(ctx),
        crate::cli::ProjectsCommand::Create(create) => {
            create_project(ctx, &create.name, create.visibility.as_deref())
        }
        crate::cli::ProjectsCommand::Rename(rename) => {
            rename_project(ctx, &rename.id, &rename.name)
        }
        crate::cli::ProjectsCommand::Delete(delete) => {
            delete_project(ctx, &delete.id, delete.yes, delete.dry_run)
        }
        crate::cli::ProjectsCommand::Use(args) => use_project(ctx, args),
        crate::cli::ProjectsCommand::Unassigned(_) => unassigned(ctx),
        crate::cli::ProjectsCommand::File(args) => file_session(ctx, args),
        crate::cli::ProjectsCommand::Access(args) => access(ctx, args),
        crate::cli::ProjectsCommand::SetVisibility(args) => {
            set_visibility(ctx, &args.id, &args.visibility)
        }
    }
}

/// `mn projects access …` — the Sharing page from the terminal.
fn access(ctx: &AppContext, args: &crate::cli::ProjectsAccessArgs) -> Result<Outcome> {
    match &args.action {
        crate::cli::ProjectsAccessCommand::List(list) => access_list(ctx, &list.id),
        crate::cli::ProjectsAccessCommand::Grant(grant) => access_grant(
            ctx,
            &grant.id,
            grant.user.as_deref(),
            grant.team.as_deref(),
            &grant.level,
        ),
        crate::cli::ProjectsAccessCommand::Revoke(revoke) => access_revoke(
            ctx,
            &revoke.id,
            revoke.user.as_deref(),
            revoke.team.as_deref(),
        ),
    }
}

fn access_list(ctx: &AppContext, id: &str) -> Result<Outcome> {
    let id = id.trim();
    anyhow::ensure!(!id.is_empty(), "a project id is required");
    let client = signed_in_client(ctx)?;
    let access = client.project_access(id)?;

    Ok(Outcome::new(
        "projects.access.list",
        render_access(&access),
        json!({ "access": access_json(&access) }),
    ))
}

fn access_grant(
    ctx: &AppContext,
    id: &str,
    user: Option<&str>,
    team: Option<&str>,
    level: &str,
) -> Result<Outcome> {
    let id = id.trim();
    anyhow::ensure!(!id.is_empty(), "a project id is required");
    let level = normalized_level(level)?;
    let subject = exactly_one_subject(user, team)?;
    let client = signed_in_client(ctx)?;
    client.grant_project_access(id, subject.user, subject.team, &level)?;

    Ok(Outcome::new(
        "projects.access.grant",
        format!("Granted {} on {id} to {}\n", level, subject.label()),
        json!({
            "project_id": id,
            "user_id": subject.user,
            "team_id": subject.team,
            "level": level,
        }),
    ))
}

fn access_revoke(
    ctx: &AppContext,
    id: &str,
    user: Option<&str>,
    team: Option<&str>,
) -> Result<Outcome> {
    let id = id.trim();
    anyhow::ensure!(!id.is_empty(), "a project id is required");
    let subject = exactly_one_subject(user, team)?;
    let client = signed_in_client(ctx)?;
    client.revoke_project_access(id, subject.kind, subject.id)?;

    Ok(Outcome::new(
        "projects.access.revoke",
        format!("Revoked {} grant on {id}\n", subject.label()),
        json!({
            "project_id": id,
            "kind": subject.kind,
            "subject": subject.id,
        }),
    ))
}

/// The one subject a grant or revoke names, already checked.
struct AccessSubject<'a> {
    user: Option<&'a str>,
    team: Option<&'a str>,
    id: &'a str,
    kind: &'static str,
}

impl AccessSubject<'_> {
    fn label(&self) -> String {
        match (self.user, self.team) {
            (Some(user), None) => format!("user {user}"),
            (None, Some(team)) => format!("team {team}"),
            _ => self.id.to_string(),
        }
    }
}

fn exactly_one_subject<'a>(
    user: Option<&'a str>,
    team: Option<&'a str>,
) -> Result<AccessSubject<'a>> {
    match (
        user.map(str::trim).filter(|v| !v.is_empty()),
        team.map(str::trim).filter(|v| !v.is_empty()),
    ) {
        (Some(user), None) => Ok(AccessSubject {
            user: Some(user),
            team: None,
            id: user,
            kind: "users",
        }),
        (None, Some(team)) => Ok(AccessSubject {
            user: None,
            team: Some(team),
            id: team,
            kind: "teams",
        }),
        _ => anyhow::bail!("name exactly one of --user <user-id> or --team <team-id>"),
    }
}

fn normalized_level(level: &str) -> Result<String> {
    let level = level.trim().to_ascii_lowercase();
    if matches!(level.as_str(), "viewer" | "developer" | "admin") {
        Ok(level)
    } else {
        anyhow::bail!("unknown level {level:?}; use viewer, developer or admin")
    }
}

/// `mn projects set-visibility <id> <org|restricted>`.
fn set_visibility(ctx: &AppContext, id: &str, visibility: &str) -> Result<Outcome> {
    let id = id.trim();
    anyhow::ensure!(!id.is_empty(), "a project id is required");
    let visibility = visibility.trim().to_ascii_lowercase();
    anyhow::ensure!(
        matches!(visibility.as_str(), "org" | "restricted"),
        "unknown visibility {visibility:?}; use `org` or `restricted`"
    );
    let client = signed_in_client(ctx)?;
    let project = client.set_project_visibility(id, &visibility)?;

    Ok(Outcome::new(
        "projects.set_visibility",
        format!(
            "Project {} is now {}-visible (you: {})\n",
            project.name, project.visibility, project.access_level
        ),
        json!({ "project": project_json(&project) }),
    ))
}

fn access_json(access: &ProjectAccess) -> serde_json::Value {
    json!({
        "project_id": access.project_id,
        "visibility": access.visibility,
        "people": access.people.iter().map(person_json).collect::<Vec<_>>(),
        "teams": access.teams.iter().map(team_access_json).collect::<Vec<_>>(),
    })
}

fn person_json(person: &AccessPerson) -> serde_json::Value {
    json!({
        "user_id": person.user_id,
        "email": person.email,
        "name": person.name,
        "org_role": person.org_role,
        "level": person.level,
        "effective": person.effective,
    })
}

fn team_access_json(team: &AccessTeam) -> serde_json::Value {
    json!({
        "team_id": team.team_id,
        "name": team.name,
        "member_count": team.member_count,
        "level": team.level,
        "effective": team.effective,
    })
}

/// The Sharing page as text: grant, effective level, and the union rule that
/// connects them, so a reader can tell why someone reaches a project.
fn render_access(access: &ProjectAccess) -> String {
    let mut out = format!(
        "Access for {} (visibility {})\n\n",
        access.project_id, access.visibility
    );

    out.push_str("People\n");
    if access.people.is_empty() {
        out.push_str("  none\n");
    }
    for person in &access.people {
        let name = if person.name.is_empty() {
            String::new()
        } else {
            format!(" ({})", person.name)
        };
        out.push_str(&format!(
            "  {}  org {}  grant {}  effective {}  {}{}\n",
            person.email,
            person.org_role,
            person.level.as_deref().unwrap_or("none"),
            person.effective.as_deref().unwrap_or("none"),
            person.user_id,
            name
        ));
    }

    out.push_str("\nTeams\n");
    if access.teams.is_empty() {
        out.push_str("  none\n");
    }
    for team in &access.teams {
        out.push_str(&format!(
            "  {}  grant {}  effective {}  {} member(s)  {}\n",
            team.name,
            team.level.as_deref().unwrap_or("none"),
            team.effective,
            team.member_count,
            team.team_id
        ));
    }

    out.push_str(
        "\nEffective is the union rule: the highest of org role, direct grant, \
         team grants, and the visibility default (developer for members on an \
         org-visible project). A grant can only raise a level, never lower it.\n",
    );
    out
}

/// `mn projects unassigned` — the sessions no project has claimed.
///
/// The console calls this queue "awaiting a project"; it exists because a
/// machine that never learned its project reports honestly with none instead of
/// guessing. Filing one is `mn projects file <id>` here or the button on the
/// console's page — both write the same row.
fn unassigned(ctx: &AppContext) -> Result<Outcome> {
    let client = signed_in_client(ctx)?;
    let rows: Vec<_> = client
        .sessions()?
        .sessions
        .into_iter()
        .filter(|session| {
            session
                .project_id
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        })
        .collect();

    let data = json!({
        "count": rows.len(),
        "sessions": rows
            .iter()
            .map(|session| json!({
                "id": session.id,
                "status": session.status,
                "model": session.model,
                "tokens": session.tokens,
                "cost_usd": session.cost_usd,
                "started_at": session.started_at,
            }))
            .collect::<Vec<_>>(),
    });

    if rows.is_empty() {
        return Ok(Outcome::new(
            "projects.unassigned",
            "No unassigned sessions: every recorded session is filed under a project.\n"
                .to_string(),
            data,
        ));
    }

    let mut text = format!("Unassigned sessions ({})\n\n", rows.len());
    for row in rows.iter().take(50) {
        text.push_str(&format!(
            "  {}\n    {} · {} tok · {} · started {}\n",
            row.id,
            if row.model.is_empty() {
                "unknown model"
            } else {
                row.model.as_str()
            },
            row.tokens,
            if row.status.is_empty() {
                "unknown"
            } else {
                row.status.as_str()
            },
            row.started_at.get(..16).unwrap_or(&row.started_at),
        ));
    }
    if rows.len() > 50 {
        text.push_str(&format!("  … and {} more\n", rows.len() - 50));
    }
    let tail = match ctx.config().project.as_deref() {
        Some(id) => format!(
            "\nFile one: `mn projects file <id>` — into {id}.\nConsole: {}\n",
            crate::context::console_url("sessions")
        ),
        None => format!(
            "\nFile one: `mn projects use <id>` picks the project, then `mn projects file <session>`.\nConsole: {}\n",
            crate::context::console_url("sessions")
        ),
    };
    text.push_str(&tail);

    Ok(Outcome::new("projects.unassigned", text, data))
}

/// `mn projects file <session>` — file one recorded session under a project.
///
/// The project defaults to the one this machine reports to, so the common case
/// after `mn projects use` is one argument. `--project` covers the other case:
/// an administrator filing someone else's session from a machine that reports
/// somewhere else.
fn file_session(ctx: &AppContext, args: &crate::cli::ProjectsFileArgs) -> Result<Outcome> {
    let session = args.session.trim();
    if session.is_empty() {
        anyhow::bail!("name the session to file: `mn projects file <session-id>`");
    }
    let project = args
        .project
        .clone()
        .or_else(|| ctx.config().project.clone())
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "no project to file into: pick one with `mn projects use <id>`, or pass \
                 `--project <id>`"
            )
        })?;

    let client = signed_in_client(ctx)?;
    client.assign_session(session, Some(&project))?;

    Ok(Outcome::new(
        "projects.file",
        format!(
            "Filed {session} under {project}.\nConsole: {}\n",
            crate::context::console_url("sessions")
        ),
        json!({ "session": session, "project_id": project }),
    ))
}

/// `mn projects list` — every project this credential can see.
fn list(ctx: &AppContext) -> Result<Outcome> {
    let client = signed_in_client(ctx)?;
    let response = client.projects()?;

    let data = json!({
        "projects": response.projects.iter().map(project_json).collect::<Vec<_>>(),
    });

    Ok(Outcome::new("projects.list", render_list(&response), data))
}

/// `mn projects create <name> [--visibility]` — a new project.
fn create_project(ctx: &AppContext, name: &str, visibility: Option<&str>) -> Result<Outcome> {
    // The server rejects a blank name too, but it says `name` and nothing else;
    // here the message can name the argument that is wrong.
    let name = name.trim();
    if name.is_empty() {
        anyhow::bail!("a project needs a name: `mn projects create <name>`");
    }

    let client = signed_in_client(ctx)?;
    let project = client.create_project(name, visibility)?;

    let mut text = format!("Created project {} ({})\n", project.name, project.id);
    text.push_str(&format!(
        "  visibility {} · you: {} · {} repo(s) · {} member(s)\n",
        project.visibility, project.access_level, project.repos, project.member_count
    ));
    text.push_str(&format!(
        "\nConsole: {}\n",
        crate::context::console_url("projects")
    ));

    Ok(Outcome::new(
        "projects.create",
        text,
        json!({ "project": project_json(&project) }),
    ))
}

/// `mn projects rename <id> <name>` — retitle one project.
fn rename_project(ctx: &AppContext, id: &str, name: &str) -> Result<Outcome> {
    let name = name.trim();
    if name.is_empty() {
        anyhow::bail!("a project needs a name: `mn projects rename <id> <name>`");
    }

    let client = signed_in_client(ctx)?;

    // Best effort: the old name makes the answer readable ("renamed A to B"),
    // but a failed *read* must not stop the write the person actually asked for.
    let previous = client
        .projects()
        .ok()
        .and_then(|response| response.projects.into_iter().find(|p| p.id == id))
        .map(|project| project.name);

    let project = client.rename_project(id, name)?;

    let text = match previous {
        Some(previous) if previous != project.name => {
            format!(
                "Renamed \"{previous}\" to \"{}\" ({})\n",
                project.name, project.id
            )
        }
        Some(_) => format!(
            "Project \"{}\" already had that name ({}).\n",
            project.name, project.id
        ),
        None => format!("Renamed project {} to \"{}\".\n", project.id, project.name),
    };

    Ok(Outcome::new(
        "projects.rename",
        text,
        json!({ "project": project_json(&project) }),
    ))
}

/// `mn projects delete <id> [--yes]` — destructive, so it asks first.
fn delete_project(ctx: &AppContext, id: &str, yes: bool, dry_run: bool) -> Result<Outcome> {
    let client = signed_in_client(ctx)?;

    let label = match client
        .projects()
        .ok()
        .and_then(|response| response.projects.into_iter().find(|p| p.id == id))
    {
        Some(project) => format!("{} ({})", project.name, project.id),
        None => id.to_string(),
    };

    if dry_run {
        return Ok(Outcome::new(
            "projects.delete",
            format!(
                "Would delete project {label}. Its sessions would be kept, unassigned.\nNothing was deleted.\n"
            ),
            json!({
                "dry_run": true,
                "would_delete": true,
                "deleted": false,
                "id": id,
                "label": label,
            }),
        ));
    }

    // Sessions outlive their project (`project_id` is set to NULL, not deleted),
    // which is the one thing a person about to delete should be told.
    if !confirm(
        &format!("Delete project {label}? Its sessions are kept, unassigned."),
        yes,
    )? {
        return Ok(cancelled());
    }

    client.delete_project(id)?;

    // A stored choice pointing at a project that no longer exists would refuse
    // every later report on this machine (the plane answers 404 for an unknown
    // project), so it is cleared together with the project it named.
    let unset = set_project(ctx, None)
        .ok()
        .flatten()
        .filter(|held| held == id);

    Ok(Outcome::new(
        "projects.delete",
        format!(
            "Deleted project {label}. Its sessions are now unassigned.{}\nConsole: {}\n",
            if unset.is_some() {
                "\nThis machine was filing under it; that choice is cleared too."
            } else {
                ""
            },
            crate::context::console_url("projects")
        ),
        json!({ "deleted": true, "id": id, "unset": unset.is_some() }),
    ))
}

/// `mn projects use <id> [--clear]` — file every session from this machine under
/// one project, or stop doing that.
///
/// The choice is written to `~/.memnoth/config.toml`, which [`crate::report`] and
/// [`crate::sync`] read for every row they send. The id is checked against the
/// org's list before it is stored: a typo here would otherwise surface only when
/// a finished session was refused, with the work already done and the row left
/// unassigned.
fn use_project(ctx: &AppContext, args: &crate::cli::ProjectsUseArgs) -> Result<Outcome> {
    if args.clear {
        let previous = set_project(ctx, None)?;
        let text = match previous {
            Some(previous) => {
                format!("Sessions from this machine are unassigned again (was {previous}).\n")
            }
            None => "No project was set; sessions are still unassigned.\n".to_string(),
        };
        return Ok(Outcome::new(
            "projects.use",
            text,
            json!({ "project_id": null }),
        ));
    }

    // A bare `use` answers the question rather than changing anything: which
    // project is this machine reporting to. It reads only the local config, so it
    // works signed out.
    let Some(id) = args
        .id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return Ok(current_project(ctx));
    };

    let client = signed_in_client(ctx)?;
    let response = client.projects()?;
    let Some(project) = response.projects.iter().find(|project| project.id == id) else {
        let known: Vec<String> = response
            .projects
            .iter()
            .map(|project| format!("  {}  {}", project.id, project.name))
            .collect();
        anyhow::bail!(
            "{id} is not a project this credential can see; nothing was changed.\n{}",
            if known.is_empty() {
                "There are no projects yet: `mn projects create <name>`.".to_string()
            } else {
                format!("Projects you can see:\n{}", known.join("\n"))
            }
        );
    };

    set_project(ctx, Some(project.id.clone()))?;

    let text = format!(
        "Sessions from this machine are now filed under {} ({}).\n\
         Applies to every session this config file is read for; MEMNOTH_PROJECT_ID still wins \
         over it for one run.\n",
        project.name, project.id
    );

    Ok(Outcome::new(
        "projects.use",
        text,
        json!({ "project_id": project.id, "project": project_json(project) }),
    ))
}

/// What the TUI names on its rail when a session is filed under a project.
///
/// The name when the org will say it, the id otherwise — a signed-out machine
/// still has a stored choice and should still be able to see it. `None` is the
/// unassigned queue, which the rail says in words rather than leaving blank.
pub fn filed_under(ctx: &AppContext) -> Option<String> {
    let id = crate::report::project_id(ctx)?;
    let name = crate::cloud::signed_in_client(ctx)
        .ok()
        .and_then(|client| client.projects().ok())
        .and_then(|list| list.projects.into_iter().find(|project| project.id == id))
        .map(|project| project.name);
    Some(match name {
        Some(name) => format!("{name} ({id})"),
        None => id,
    })
}

/// Which project this machine is filing under, from the config and the env.
fn current_project(ctx: &AppContext) -> Outcome {
    let stored = ctx
        .config()
        .project
        .clone()
        .filter(|id| !id.trim().is_empty());
    let env = std::env::var("MEMNOTH_PROJECT_ID")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());

    let text = match (&stored, &env) {
        (_, Some(env)) => format!(
            "MEMNOTH_PROJECT_ID files reports under {env}, which overrides the stored choice{}.\n",
            stored
                .as_deref()
                .map(|id| format!(" ({id})"))
                .unwrap_or_default()
        ),
        (Some(id), None) => format!(
            "Sessions from this machine are filed under {id}.\n\
             `mn projects use --clear` stops that.\n"
        ),
        (None, None) => "No project set: sessions report as unassigned.\n\
                          `mn projects use <id>` files them under one.\n"
            .to_string(),
    };

    Outcome::new(
        "projects.use",
        text,
        json!({ "project_id": stored, "env_project_id": env }),
    )
}

/// Write (or clear) the stored project, returning what was there before.
pub(crate) fn set_project(ctx: &AppContext, project: Option<String>) -> Result<Option<String>> {
    let mut config = ctx.config_mut();
    let previous = config.project.take();
    config.project = project;
    config.save(&ctx.config_path)?;
    Ok(previous)
}

/// The answer when the person says no: not a failure, so the exit code is 0.
fn cancelled() -> Outcome {
    Outcome::new(
        "projects.delete",
        "Cancelled: nothing was deleted.\n",
        json!({ "cancelled": true }),
    )
}

/// The one project shape both the text and the envelope are built from.
fn project_json(project: &ProjectInfo) -> serde_json::Value {
    json!({
        "id": project.id,
        "name": project.name,
        "visibility": project.visibility,
        "access_level": project.access_level,
        "member_count": project.member_count,
        "repos": project.repos,
        "created_at": project.created_at,
    })
}

/// The list, or a sentence that tells the reader what to do next.
///
/// An empty table is indistinguishable from a broken one, so an org with no
/// projects gets prose and both ways to make one.
fn render_list(response: &ProjectsResponse) -> String {
    if response.projects.is_empty() {
        return format!(
            "No projects yet.\n\nCreate one with `mn projects create <name>`, or in the console: {}\n",
            crate::context::console_url("projects")
        );
    }

    let mut out = String::new();
    out.push_str(&format!("Projects ({})\n\n", response.projects.len()));
    for project in &response.projects {
        out.push_str(&render_row(project));
    }
    out.push_str(&format!(
        "\nNew project: `mn projects create <name>` · console: {}\n",
        crate::context::console_url("projects")
    ));
    out
}

/// One project: the name for reading, then the facts every other verb needs.
fn render_row(project: &ProjectInfo) -> String {
    format!(
        "{}\n  id {} · vis {} · you: {} · {} repo(s) · {} member(s)\n",
        project.name,
        project.id,
        project.visibility,
        project.access_level,
        project.repos,
        project.member_count
    )
}

/// A compact inventory of project names: a `projects=<n>` count header, then
/// one name per line in the order supplied. Names are copied verbatim — no
/// sorting, trimming or decoration — so the caller's order is the record.
/// An empty slice is just the zero header, with no trailing names or newline.
pub fn render_project_inventory(names: &[String]) -> String {
    let mut lines = Vec::with_capacity(names.len() + 1);
    lines.push(format!("projects={}", names.len()));
    lines.extend(names.iter().cloned());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str, id: &str) -> ProjectInfo {
        ProjectInfo {
            id: id.into(),
            name: name.into(),
            visibility: "org".into(),
            access_level: "admin".into(),
            member_count: 4,
            repos: 2,
            created_at: "2026-01-01T00:00:00Z".into(),
        }
    }

    #[test]
    fn an_empty_list_says_how_to_make_one() {
        let text = render_list(&ProjectsResponse { projects: vec![] });
        assert!(text.contains("No projects yet"), "{text}");
        assert!(text.contains("mn projects create"), "{text}");
        assert!(!text.contains("Projects (0)"), "{text}");
    }

    #[test]
    fn a_row_carries_the_name_and_the_id_every_other_verb_takes() {
        let response = ProjectsResponse {
            projects: vec![project("acme-api", "3f2a")],
        };
        let text = render_list(&response);
        assert!(text.contains("Projects (1)"), "{text}");
        assert!(text.contains("acme-api"), "{text}");
        assert!(text.contains("id 3f2a"), "{text}");
        assert!(text.contains("you: admin"), "{text}");
    }

    #[test]
    fn refusing_a_delete_is_not_a_failure() {
        let outcome = cancelled();
        assert_eq!(outcome.command, "projects.delete");
        assert_eq!(outcome.exit_code, 0);
        assert!(outcome.text.contains("Cancelled"), "{}", outcome.text);
        assert_eq!(outcome.data["cancelled"], json!(true));
    }

    #[test]
    fn access_list_prints_effective_levels_and_the_union_rule() {
        let access = ProjectAccess {
            project_id: "p1".into(),
            visibility: "restricted".into(),
            people: vec![AccessPerson {
                user_id: "u1".into(),
                email: "dev@example.com".into(),
                name: "Dev".into(),
                org_role: "member".into(),
                level: Some("viewer".into()),
                effective: Some("developer".into()),
            }],
            teams: vec![AccessTeam {
                team_id: "t1".into(),
                name: "platform".into(),
                member_count: 3,
                level: Some("developer".into()),
                effective: "developer".into(),
            }],
        };
        let text = render_access(&access);
        assert!(text.contains("dev@example.com"), "{text}");
        assert!(text.contains("grant viewer"), "{text}");
        assert!(text.contains("effective developer"), "{text}");
        assert!(text.contains("union rule"), "{text}");
        assert!(text.contains("platform"), "{text}");
    }

    #[test]
    fn a_grant_names_exactly_one_subject_at_a_known_level() {
        assert!(exactly_one_subject(Some("u1"), None).is_ok());
        assert!(exactly_one_subject(None, Some("t1")).is_ok());
        assert!(exactly_one_subject(Some("u1"), Some("t1")).is_err());
        assert!(exactly_one_subject(None, None).is_err());
        assert_eq!(normalized_level(" Viewer ").unwrap(), "viewer");
        assert!(normalized_level("owner").is_err());
    }

    #[test]
    fn the_envelope_carries_the_whole_project() {
        let value = project_json(&project("acme-api", "3f2a"));
        assert_eq!(value["id"], json!("3f2a"));
        assert_eq!(value["visibility"], json!("org"));
        assert_eq!(value["repos"], json!(2));
        assert_eq!(value["member_count"], json!(4));
    }

    #[test]
    fn project_inventory_lists_mixed_names_in_input_order_after_the_count() {
        let names = vec![
            "alpha".to_string(),
            "Project Two".to_string(),
            "zürich-ops".to_string(),
        ];
        assert_eq!(
            render_project_inventory(&names),
            "projects=3\nalpha\nProject Two\nzürich-ops"
        );
    }

    #[test]
    fn project_inventory_of_no_names_is_only_the_zero_header() {
        assert_eq!(render_project_inventory(&[]), "projects=0");
    }
}
