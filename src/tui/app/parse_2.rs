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
