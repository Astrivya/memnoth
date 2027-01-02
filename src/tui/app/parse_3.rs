/// Validate flags on vault write commands before any default is applied.
///
/// `split_flags` turns a bare `--apply` into `"true"` and `--apply=false` into
/// `"false"`, so a boolean option is accepted only as the bare form. Numeric
/// options must parse as whole numbers; positionals must match the command's
/// documented shape (quoted names with spaces count as one argument).
fn strict_vault_write_options(action: &str, rest: &[String]) -> Option<Parsed> {
    let (allowed_values, allowed_bools): (&[&str], &[&str]) = match action {
        "gc" => (&["keep"], &["apply"]),
        "forget" => (&["reason"], &["apply"]),
        "correct" => (&["summary", "new-name", "reason", "confidence"], &[]),
        _ => return None,
    };
    let separator = rest.iter().position(|token| token == "--");
    let (before, after) = match separator {
        Some(index) => (&rest[..index], &rest[index + 1..]),
        None => (rest, &[][..]),
    };
    let (flags, mut positional) = split_flags(before);
    positional.extend(after.iter().cloned());
    for (key, value) in &flags {
        if allowed_bools.contains(&key.as_str()) {
            if value != "true" {
                return Some(Parsed::Usage(format!(
                    "invalid --{key}={value}: use bare --{key} for /vault {action}"
                )));
            }
        } else if !allowed_values.contains(&key.as_str()) {
            return Some(Parsed::Usage(format!(
                "unknown option --{key} for /vault {action} — run `mn vault {action} --help`"
            )));
        }
    }
    if let Some(value) = flags.get("keep")
        && value.parse::<usize>().is_err()
    {
        return Some(Parsed::Usage(format!(
            "invalid --keep {value:?}: expected a whole number"
        )));
    }
    if let Some(value) = flags.get("confidence")
        && value.parse::<f64>().is_err()
    {
        return Some(Parsed::Usage(format!(
            "invalid --confidence {value:?}: expected a number"
        )));
    }
    match action {
        "gc" if !positional.is_empty() => Some(Parsed::Usage(
            "usage: /vault gc [--keep N] [--apply]".to_string(),
        )),
        "forget" if positional.len() != 1 => Some(Parsed::Usage(
            "usage: /vault forget \"<name>\" [--reason TEXT] [--apply] — quote names with spaces"
                .to_string(),
        )),
        _ => None,
    }
}

fn parse_vault(args: &[String]) -> Parsed {
    // No argument opens the surface. A usage dump under a key that is supposed
    // to be a place to look at beliefs is what made the vault feel like a
    // database; `/vault help` still prints the verbs for anyone who wants them.
    let Some(action) = args.first() else {
        return Parsed::VaultOpen { subject: None };
    };
    let rest = &args[1..];
    // Write commands refuse bad options instead of falling back to a default
    // and quietly changing saved memory. Session conveniences (bare `--kind
    // decision`, quoted names, `--` separator) still work, but unknown flags,
    // `--apply=false`, non-numeric `--keep` and unquoted multi-word names fail.
    if let Some(invalid) = strict_vault_write_options(action, rest) {
        return invalid;
    }
    match action.as_str() {
        "help" => Parsed::Usage(VAULT_USAGE.to_string()),
        "init" => {
            let (flags, positional) = split_flags(rest);
            if let Some(extra) = positional.first() {
                return Parsed::Unknown(format!("unexpected argument {extra:?} for /vault init"));
            }
            let local = flags
                .get("local")
                .is_some_and(|value| value != "false" && value != "0");
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Init { local },
            }))
        }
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
            let dry_run = flags
                .get("dry-run")
                .or_else(|| flags.get("dry_run"))
                .is_some_and(|value| value != "false" && value != "0");
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Sync {
                    project,
                    team,
                    dry_run,
                },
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
        "affected" => {
            let (flags, positional) = split_flags(rest);
            match positional.first() {
                Some(name) => Parsed::Run(Verb::Vault(VaultArgs {
                    action: VaultCommand::Affected {
                        name: name.clone(),
                        terms: flags.get("term").cloned().into_iter().collect(),
                        limit: flags
                            .get("limit")
                            .and_then(|value| value.parse().ok())
                            .unwrap_or(20),
                    },
                })),
                None => Parsed::Usage(
                    "usage: /vault affected <name> [--term WORD] [--limit N]".to_string(),
                ),
            }
        }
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
                    "usage: /vault correct <name> --summary <text> [--new-name <name>] [--reason ...]".to_string(),
                );
            }
            let summary = flags.get("summary").cloned();
            let new_name = flags.get("new-name").cloned();
            let confidence = flags.get("confidence").and_then(|value| value.parse().ok());
            if summary.is_none() && new_name.is_none() && confidence.is_none() {
                return Parsed::Usage(
                    "nothing to change: use `/vault correct <name> --summary <text>` (or --new-name / --confidence)".to_string(),
                );
            }
            Parsed::Run(Verb::Vault(VaultArgs {
                action: VaultCommand::Correct {
                    name: positional.join(" "),
                    new_name,
                    summary,
                    confidence,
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
    let usage = || Parsed::Usage("usage: /vault remember <name> [--kind K] <fact>".to_string());
    let separator = rest.iter().position(|token| token == "--");
    let (before, after) = match separator {
        Some(index) => (&rest[..index], Some(&rest[index + 1..])),
        None => (rest, None),
    };
    let Some((name, remaining)) = before.split_first() else {
        return usage();
    };
    if name.starts_with("--") {
        return usage();
    }
    let named_with_separator = separator.is_some();
    let mut name_words = vec![name.clone()];
    let mut kind = "fact".to_string();
    let mut confidence = None;
    let mut entity_kind = "concept".to_string();
    let mut text = Vec::new();
    let mut iter = remaining.iter();
    while let Some(token) = iter.next() {
        match token.as_str() {
            "--kind" => kind = iter.next().cloned().unwrap_or_else(|| "fact".into()),
            "--confidence" => match iter.next() {
                Some(value) => match value.parse() {
                    Ok(parsed) => confidence = Some(parsed),
                    Err(_) => {
                        return Parsed::Usage(format!(
                            "invalid --confidence {value:?}: expected a number"
                        ));
                    }
                },
                None => return usage(),
            },
            "--entity-kind" => {
                entity_kind = iter.next().cloned().unwrap_or_else(|| "concept".into())
            }
            other if other.starts_with("--") => {
                let bare = &other[2..];
                if OBSERVATION_KINDS.contains(&bare) {
                    kind = bare.to_string();
                } else if named_with_separator {
                    name_words.push(other.to_string());
                } else {
                    text.push(other.to_string());
                }
            }
            other if named_with_separator => name_words.push(other.to_string()),
            other => text.push(other.to_string()),
        }
    }
    if let Some(after) = after {
        text.extend(after.iter().cloned());
    }
    if text.is_empty() {
        return Parsed::Usage("the fact is empty: /vault remember <name> <fact>".to_string());
    }
    Parsed::Run(Verb::Vault(VaultArgs {
        action: VaultCommand::Remember {
            name: name_words.join(" "),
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
const CONTEXT_USAGE: &str = "usage: /context <search <query>|remember <kind> <text>|explain <id-or-query>|pack <task>|stale|timeline <entity-or-id>|diff [--base REF] [--since-ms MS]|distill [--session NAME] [--apply]>";

/// `/context search|remember|explain|pack|stale` — the same unified context
/// verb the CLI exposes, built inline so the session parser and `mn context`
/// cannot drift about flags or defaults.
fn parse_context(args: &[String]) -> Parsed {
    let Some(action) = args.first() else {
        return Parsed::Usage(CONTEXT_USAGE.to_string());
    };
    let rest = &args[1..];
    match action.as_str() {
        "help" | "--help" | "-h" => Parsed::Usage(CONTEXT_USAGE.to_string()),
        "search" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage(
                    "usage: /context search <query> [--scope all|vault|code] [--type TYPE] [--as-of WHEN]"
                        .to_string(),
                );
            }
            let limit = match flags.get("limit") {
                Some(value) => match value.parse() {
                    Ok(limit) => limit,
                    Err(_) => {
                        return Parsed::Usage(
                            "usage: /context search <query> [--limit N]".to_string(),
                        );
                    }
                },
                None => 10,
            };
            Parsed::Run(Verb::Context(ContextArgs {
                action: ContextCommand::Search {
                    query: positional,
                    scope: flags
                        .get("scope")
                        .cloned()
                        .unwrap_or_else(|| "all".to_string()),
                    type_filter: flags
                        .get("type")
                        .or_else(|| flags.get("kind"))
                        .cloned(),
                    as_of: flags
                        .get("as-of")
                        .or_else(|| flags.get("as_of"))
                        .cloned(),
                    limit,
                },
            }))
        }
        "remember" => {
            let (flags, positional) = split_flags(rest);
            let Some((kind, text)) = positional.split_first() else {
                return Parsed::Usage(
                    "usage: /context remember <kind> <text> [--name NAME] [--scope SCOPE] [--confidence N]"
                        .to_string(),
                );
            };
            let lower = kind.to_ascii_lowercase();
            if !crate::context::unified::ALLOWED_KINDS.contains(&lower.as_str()) {
                return Parsed::Usage(format!(
                    "unknown context kind {kind:?}; use one of {}",
                    crate::context::unified::ALLOWED_KINDS.join(", ")
                ));
            }
            if text.is_empty() {
                return Parsed::Usage(
                    "usage: /context remember <kind> <text> [--name NAME] [--scope SCOPE]".to_string(),
                );
            }
            let confidence = match flags.get("confidence") {
                Some(value) => match value.parse::<f64>() {
                    Ok(confidence) => Some(confidence),
                    Err(_) => {
                        return Parsed::Usage(
                            "--confidence must be between 0.0 and 1.0".to_string(),
                        );
                    }
                },
                None => None,
            };
            Parsed::Run(Verb::Context(ContextArgs {
                action: ContextCommand::Remember {
                    kind: lower,
                    text: text.to_vec(),
                    name: flags.get("name").cloned(),
                    scope: flags
                        .get("scope")
                        .cloned()
                        .unwrap_or_else(|| "workspace".to_string()),
                    confidence,
                },
            }))
        }
        "explain" => {
            let (flags, positional) = split_flags(rest);
            let id = match flags.get("id") {
                Some(value) => match value.parse::<i64>() {
                    Ok(id) => Some(id),
                    Err(_) => {
                        return Parsed::Usage("--id must be a vault entity id".to_string());
                    }
                },
                None => None,
            };
            let symbol = flags.get("symbol").cloned();
            if positional.is_empty() && id.is_none() && symbol.is_none() {
                return Parsed::Usage("usage: /context explain <id-or-query>".to_string());
            }
            Parsed::Run(Verb::Context(ContextArgs {
                action: ContextCommand::Explain {
                    target: positional.join(" "),
                    symbol,
                    id,
                    as_of: flags
                        .get("as-of")
                        .or_else(|| flags.get("as_of"))
                        .cloned(),
                },
            }))
        }
        "pack" => {
            let (flags, positional) = split_flags(rest);
            if positional.is_empty() {
                return Parsed::Usage(
                    "usage: /context pack <task> [--budget N] [--scope all|vault|code]".to_string(),
                );
            }
            let budget = match flags.get("budget") {
                Some(value) => match value.parse() {
                    Ok(budget) => budget,
                    Err(_) => {
                        return Parsed::Usage("--budget must be a whole number of tokens".to_string());
                    }
                },
                None => 1200,
            };
            let limit = flags
                .get("limit")
                .and_then(|value| value.parse().ok())
                .unwrap_or(20);
            Parsed::Run(Verb::Context(ContextArgs {
                action: ContextCommand::Pack {
                    task: positional,
                    budget,
                    scope: flags
                        .get("scope")
                        .cloned()
                        .unwrap_or_else(|| "all".to_string()),
                    type_filter: flags
                        .get("type")
                        .or_else(|| flags.get("kind"))
                        .cloned(),
                    as_of: flags
                        .get("as-of")
                        .or_else(|| flags.get("as_of"))
                        .cloned(),
                    limit,
                },
            }))
        }
        "stale" => {
            let (flags, positional) = split_flags(rest);
            let limit = flags
                .get("limit")
                .and_then(|value| value.parse().ok())
                .unwrap_or(100);
            Parsed::Run(Verb::Context(ContextArgs {
                action: ContextCommand::Stale {
                    name: flags
                        .get("name")
                        .cloned()
                        .or_else(|| positional.first().cloned()),
                    scope: flags.get("scope").cloned(),
                    limit,
                },
            }))
        }
        "timeline" => {
            let (flags, positional) = split_flags(rest);
            let Some(target) = positional.first() else {
                return Parsed::Usage(
                    "usage: /context timeline <entity-or-id> [--limit N]".to_string(),
                );
            };
            let limit = match flags.get("limit") {
                Some(value) => match value.parse() {
                    Ok(limit) => limit,
                    Err(_) => {
                        return Parsed::Usage("--limit must be a whole number".to_string());
                    }
                },
                None => 50,
            };
            Parsed::Run(Verb::Context(ContextArgs {
                action: ContextCommand::Timeline {
                    target: target.clone(),
                    limit,
                },
            }))
        }
        "diff" => {
            let (flags, _) = split_flags(rest);
            let since_ms = match flags.get("since-ms").or_else(|| flags.get("since_ms")) {
                Some(value) => match value.parse() {
                    Ok(ms) => Some(ms),
                    Err(_) => {
                        return Parsed::Usage(
                            "--since-ms must be an epoch millisecond timestamp".to_string(),
                        );
                    }
                },
                None => None,
            };
            Parsed::Run(Verb::Context(ContextArgs {
                action: ContextCommand::Diff {
                    base: flags.get("base").cloned(),
                    since_ms,
                },
            }))
        }
        "distill" => {
            let (flags, _) = split_flags(rest);
            Parsed::Run(Verb::Context(ContextArgs {
                action: ContextCommand::Distill {
                    session: flags.get("session").cloned(),
                    apply: flags.contains_key("apply"),
                },
            }))
        }
        other => Parsed::Unknown(format!(
            "unknown context subcommand {other:?} - use search, remember, explain, pack, stale, timeline, diff or distill"
        )),
    }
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
                    brief: flags.get("brief").cloned(),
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
