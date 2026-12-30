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
    let phone = flags.contains_key("phone");
    let host = flags.get("host").cloned();
    let token = flags.get("token").cloned();
    if let Some(conflict) = crate::integrations::serve::phone_conflict(
        phone,
        host.as_deref(),
        token.as_deref(),
    ) {
        return Parsed::Usage(format!(
            "usage: /serve [--port N] [--allow-prompts] [--host HOST] [--token SECRET] | /serve [--port N] [--allow-prompts] --phone — {conflict}"
        ));
    }
    Parsed::Run(Verb::Serve(ServeArgs {
        port: flags
            .get("port")
            .and_then(|value| value.parse().ok())
            .unwrap_or(3030),
        host,
        phone,
        allow_prompts: flags.contains_key("allow-prompts"),
        cors: flags.contains_key("cors"),
        token,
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
        // Real `mn mcp` commands with no session form. `Usage` would read as
        // "add an argument", and no argument makes them run here.
        Some(
            action @ ("apply" | "connect" | "disconnect" | "exposes" | "logs" | "manifest"
            | "profile" | "remove" | "restart" | "sync" | "watch"),
        ) => Parsed::Info(format!(
            "`mcp {action}` does not run inside a session; run it in a terminal:\n  memnoth mcp {}",
            args.join(" ")
        )),
        _ => Parsed::Usage("usage: /mcp <doctor|token|refresh|list|activity|test>".to_string()),
    }
}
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
        "remove-member" => {
            let (flags, positional) = split_flags(rest);
            let Some(user_id) = positional.first() else {
                return Parsed::Usage(ORG_USAGE.to_string());
            };
            let dry_run = flags.contains_key("dry_run") || flags.contains_key("dry-run");
            if !flags.contains_key("yes") && !dry_run {
                // Same reason as `/projects delete`: the confirmation reads stdin,
                // which the session owns, so the answer has to be a typed flag.
                return Parsed::Usage(
                    "removing an org member asks for confirmation, and this session owns the \
                     terminal — answer it by typing the flag:\n  /org remove-member <user-id> \
                     --yes (or add --dry-run to see who would go)"
                        .to_string(),
                );
            }
            Parsed::Run(Verb::Org(OrgArgs {
                action: OrgCommand::RemoveMember(OrgRemoveMemberArgs {
                    user_id: user_id.clone(),
                    yes: flags.contains_key("yes"),
                    dry_run,
                    json: false,
                }),
            }))
        }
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
            let (flags, positional) = split_flags(rest);
            let (Some(id), Some(user_id)) = (positional.first(), positional.get(1)) else {
                return Parsed::Usage("usage: /teams remove-member <id> <user-id>".to_string());
            };
            let dry_run = flags.contains_key("dry_run") || flags.contains_key("dry-run");
            if !flags.contains_key("yes") && !dry_run {
                // Same reason as `/projects delete`: the confirmation reads stdin,
                // which the session owns, so the answer has to be a typed flag.
                return Parsed::Usage(
                    "removing a team member asks for confirmation, and this session owns the \
                     terminal — answer it by typing the flag:\n  /teams remove-member <id> \
                     <user-id> --yes (or add --dry-run to see who would go)"
                        .to_string(),
                );
            }
            Parsed::Run(Verb::Teams(TeamsArgs {
                action: TeamsCommand::RemoveMember(TeamsRemoveMemberArgs {
                    id: id.clone(),
                    user_id: user_id.clone(),
                    yes: flags.contains_key("yes"),
                    dry_run,
                    json: false,
                }),
            }))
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
