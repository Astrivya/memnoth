/// What the team board has to report, newest first.
///
/// The brief is drawn before the first command and after every one, so this
/// reads the local coordination room only: the file is already on disk and
/// nothing here waits on the cloud. A machine in no team says so in one row
/// instead of drawing an empty table, and the first launch says nothing — its
/// brief is a setup list.
fn team_updates(
    ctx: &AppContext,
    identity: Option<&crate::auth::Identity>,
    first_run: bool,
    remote: &[TeamUpdate],
) -> Vec<TeamUpdate> {
    let sentence = |text: &str| {
        vec![TeamUpdate {
            age: String::new(),
            actor: String::new(),
            text: text.to_string(),
            unread: false,
            command: None,
            at: 0,
        }]
    };
    let action = |command: &str, description: &str| TeamUpdate {
        age: String::new(),
        actor: String::new(),
        text: description.to_string(),
        unread: false,
        command: Some(command.to_string()),
        at: 0,
    };
    if first_run {
        return Vec::new();
    }
    match identity {
        Some(identity) if identity.in_team() => {}
        Some(_) => {
            return vec![action(
                "/teams",
                "create a team, or join one with an invite code",
            )];
        }
        None => return vec![action("/login", "sign in to share memory with a team")],
    }
    // The cloud's rows are already events: no local board file is needed to
    // show what teammates did.
    let remote_rows = || {
        let mut rows = remote.to_vec();
        rows.sort_by_key(|row| std::cmp::Reverse(row.at));
        rows.truncate(3);
        rows
    };
    if !ctx.coord_path().exists() {
        if !remote.is_empty() {
            return remote_rows();
        }
        // Nothing to report yet, so the section offers what there is to do
        // instead of a sentence that ends the thought.
        return vec![
            action("/teams tasks", "open the board and claim work"),
            action("/teams inbox", "read messages and handoffs"),
        ];
    }
    let Ok(coord) = memnoth_coord::Coord::open(&ctx.coord_path()) else {
        if !remote.is_empty() {
            return remote_rows();
        }
        return sentence("the team board could not be read");
    };
    let now = now_ms();
    // The board stores session ids, which are opaque and change per room. The
    // feed names the person: an id column tells a reader nothing.
    let names: std::collections::HashMap<String, String> = coord
        .status()
        .map(|sessions| {
            sessions
                .into_iter()
                .map(|session| (session.session_id, session.name))
                .collect()
        })
        .unwrap_or_default();
    let actor = |id: &str| {
        names
            .get(id)
            .cloned()
            .unwrap_or_else(|| id.chars().take(8).collect())
    };
    // Ages under a minute are "just now": a feed that opens on `13ms ago`
    // reports the clock, not the event.
    let age = |at: i64| update_age(at, now);
    let mut events: Vec<(i64, TeamUpdate)> = Vec::new();
    if let Ok(messages) = coord.recent_messages(4) {
        for message in messages {
            let body = message.body.split('\n').next().unwrap_or_default().trim();
            if body.is_empty() {
                continue;
            }
            events.push((
                message.created_at,
                TeamUpdate {
                    age: age(message.created_at),
                    actor: actor(&message.from_session),
                    text: body.to_string(),
                    unread: message.acked_at.is_none(),
                    command: Some("/teams inbox".to_string()),
                    at: message.created_at,
                },
            ));
        }
    }
    if let Ok(tasks) = coord.task_list() {
        for task in tasks {
            events.push((
                task.updated_at,
                TeamUpdate {
                    age: age(task.updated_at),
                    actor: task
                        .claimed_by
                        .as_deref()
                        .map(actor)
                        .unwrap_or_else(|| "board".to_string()),
                    text: format!("{} · {}", task.title, task.status.as_str()),
                    unread: false,
                    command: Some("/teams tasks".to_string()),
                    at: task.updated_at,
                },
            ));
        }
    }
    for update in remote {
        events.push((update.at, update.clone()));
    }
    events.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let rows: Vec<TeamUpdate> = events
        .into_iter()
        .take(3)
        .map(|(_, update)| update)
        .collect();
    if rows.is_empty() {
        return vec![
            action("/teams tasks", "open the board and claim work"),
            action("/teams inbox", "read messages and handoffs"),
        ];
    }
    rows
}
/// `just now` under a minute, a human age after that.
fn update_age(at: i64, now: i64) -> String {
    if now.saturating_sub(at) < 60_000 {
        "just now".to_string()
    } else {
        human_age(at, now)
    }
}
/// One cloud activity row, in the shape the team section draws.
///
/// The actor is the local part of the email: the section is one line wide, and
/// the domain is the same for every colleague in an org.
fn team_update_from_remote(item: memnoth_cloud_client::UpdateItem, now: i64) -> TeamUpdate {
    let at = chrono::DateTime::parse_from_rfc3339(&item.at)
        .map(|at| at.timestamp_millis())
        .unwrap_or(now);
    let actor = item
        .who
        .split('@')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or("team")
        .to_string();
    TeamUpdate {
        age: update_age(at, now),
        actor,
        text: item.what,
        unread: false,
        // The row is org activity, so Enter opens the team directory rather
        // than a local board view that does not hold it.
        command: Some("/teams".to_string()),
        at,
    }
}
/// Ask the control plane for the org's recent activity, at most once a minute.
///
/// The brief is rebuilt after every command; a request per rebuild would turn
/// a feed into a poll. A signed-out or teamless machine asks for nothing, and
/// an unreachable plane yields an empty feed rather than a launch failure.
fn fetch_team_updates(ctx: &AppContext, app: &mut App) {
    // Rate-limit first: the identity read walks the credential store, and
    // the brief rebuilds after every command — 59 of those 60 checks must
    // cost one Instant comparison, not a keyring round-trip.
    if app
        .team_fetch_at
        .is_some_and(|at| at.elapsed() < Duration::from_secs(60))
    {
        return;
    }
    let Some(identity) = crate::auth::signed_in_identity() else {
        return;
    };
    if !identity.in_team() {
        return;
    }
    app.team_fetch_at = Some(std::time::Instant::now());
    let tx = app.team_remote_tx.clone();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let now = now_ms();
        let rows = crate::teams::remote_updates(&ctx, 4)
            .map(|items| {
                items
                    .into_iter()
                    .map(|item| team_update_from_remote(item, now))
                    .collect()
            })
            .unwrap_or_default();
        let _ = tx.send(rows);
    });
}
/// The vault row: counters when it exists, the word `missing` when it does not.
///
/// `18 closed` is `entities_total - entities_current`: the beliefs this vault
/// stopped standing behind. It is the number that makes the vault a vault
/// rather than a notes file, and it costs one subtraction on counters the
/// engine already returns.
fn vault_fact(ctx: &AppContext) -> Fact {
    if !ctx.vault_path.exists() {
        return Fact {
            label: "vault",
            value: "not initialized".to_string(),
            state: HomeState::Missing,
        };
    }
    // One entry cache keyed by the vault file's identity: opening the
    // engine replays migrations and verifies the audit chain, and the
    // brief rebuild after every command paid that per rebuild. The file's
    // (mtime, length) changes on every write, which is exactly when the
    // counts can have changed — an unchanged file serves the last fact.
    fn stamp(ctx: &AppContext) -> Option<VaultFactKey> {
        database_stamp(&ctx.vault_path)
            .map(|(mtime_ns, len)| (mtime_ns, len, ctx.vault_path.clone()))
    }
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<(VaultFactKey, Fact)>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if let (Some(key), Ok(cache)) = (stamp(ctx), cache.lock())
        && let Some((cached_key, fact)) = &*cache
        && *cached_key == key
    {
        return fact.clone();
    }
    let fact = vault_fact_uncached(ctx);
    if let (Some(key), Ok(mut cache)) = (stamp(ctx), cache.lock()) {
        *cache = Some((key, fact.clone()));
    }
    fact
}
fn vault_fact_uncached(ctx: &AppContext) -> Fact {
    let value = match crate::vault::open_existing(ctx) {
        Ok(engine) => match engine.stats() {
            Ok(stats) => {
                if stats.entities_current <= 0 {
                    "empty · local".to_string()
                } else {
                    format!(
                        "{} beliefs · local",
                        thousands(stats.entities_current as u64)
                    )
                }
            }
            Err(_) => "unreadable · /doctor".to_string(),
        },
        Err(_) => "unreadable · /doctor".to_string(),
    };
    let state = if value.starts_with("unreadable") {
        HomeState::Missing
    } else if value.starts_with("empty") {
        HomeState::Empty
    } else {
        HomeState::Ready
    };
    Fact {
        label: "vault",
        value,
        state,
    }
}
/// How many conversations exist on disk.
///
/// Counted from file names, not from parsed transcripts: the brief is rebuilt
/// after every command, and `SessionStore::list` reads every session to derive
/// its title — the wrong price to pay for one number.
fn session_file_count(ctx: &AppContext) -> usize {
    let Ok(entries) = std::fs::read_dir(&ctx.sessions_dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| entry.path().extension().and_then(|ext| ext.to_str()) == Some("jsonl"))
        .count()
}
/// `148k tokens · ~$1.24`, or the truth that this conversation has not run yet.
///
/// The same numbers the context pane reports, from the same receipts, so the
/// brief and the rail cannot quote two different bills.
#[cfg(test)]
fn spend_line(ctx: &AppContext, session: &Session) -> String {
    let tokens = session.input_tokens.saturating_add(session.output_tokens);
    if tokens == 0 {
        return "no turns yet".to_string();
    }
    let tokens = thousands(tokens);
    match session_cost_micros(ctx, session) {
        Some(0) => format!("{tokens} tokens · free"),
        Some(micros) => format!("{tokens} tokens · ~${:.2}", micros as f64 / 1_000_000.0),
        // No rate for this model: the token count is still a fact, the bill is
        // not, and inventing one would put a number nobody measured on screen.
        None => format!("{tokens} tokens"),
    }
}
/// What this session has cost, in micro-dollars, when it can be known.
///
/// Receipts written before a model had a price carry no `cost_micros`, so the
/// rate in force is applied to their token counts here instead of leaving an
/// older conversation permanently "cost unknown". `None` means the model has no
/// price at all — the one answer that is not a number.
///
/// The brief and the context rail both call this, so the two cannot quote
/// different bills for the same conversation.
fn session_cost_micros(ctx: &AppContext, session: &Session) -> Option<u64> {
    if session.receipts.is_empty() {
        return None;
    }
    let rate = session_rate(ctx, session);
    let mut total = 0u64;
    for receipt in &session.receipts {
        total += match receipt.cost_micros {
            Some(micros) => micros,
            None => rate?.cost_micros(receipt.input_tokens, receipt.output_tokens),
        };
    }
    Some(total)
}
/// The team row. Presence and claims are local (one `coord.db`), so the row
/// says `on this machine` rather than implying two laptops agree.
#[cfg(test)]
fn vault_recent(ctx: &AppContext) -> Vec<(i64, String)> {
    let Ok(engine) = crate::vault::open_existing(ctx) else {
        return Vec::new();
    };
    let Ok(mut stmt) = engine.connection().prepare(
        "SELECT e.name, o.content, o.valid_from
         FROM observations o JOIN entities e ON e.id = o.entity_id
         WHERE o.valid_to IS NULL
         ORDER BY o.valid_from DESC, o.id DESC
         LIMIT 3",
    ) else {
        return Vec::new();
    };
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
        ))
    });
    let Ok(rows) = rows else {
        return Vec::new();
    };
    rows.filter_map(Result::ok)
        .map(|(entity, content, at)| {
            (
                at,
                format!(
                    "{entity}   {}",
                    content.split('\n').next().unwrap_or_default().trim()
                ),
            )
        })
        .collect()
}
/// The last three things that happened, newest first.
///
/// A home screen with no activity on it is a header: the facts say what exists
/// and `next` says what to do, but neither says the tool has been used. Three
/// sources answer that, all already on disk — the vault's own timeline, the
/// conversations this machine has open, and when this one last ran. Nothing is
/// counted here that was not measured.
#[cfg(test)]
fn recent_activity(ctx: &AppContext, name: &str, session: &Session) -> Vec<String> {
    let now = now_ms();
    let mut rows: Vec<(i64, String)> = Vec::new();
    if ctx.vault_path.exists() {
        rows.extend(vault_recent(ctx));
    }
    // Two conversations, not three: this session's own row is usually the
    // newest, and three files plus it would push the vault off the strip.
    for summary in SessionStore::new(ctx.sessions_dir.clone()).recent(2) {
        if summary.name == name || summary.title.is_empty() {
            continue;
        }
        // Generated filenames stay off the strip: the auto-title is the row.
        let label = if summary.name == crate::session::DEFAULT_SESSION
            || crate::session::is_generated_chat_name(&summary.name)
        {
            summary.title.clone()
        } else {
            format!("{}   {}", summary.name, summary.title)
        };
        rows.push((summary.modified_ms, label));
    }
    if let Some(last) = session
        .messages
        .iter()
        .rev()
        .find(|message| matches!(message.role, Role::User))
    {
        let title = crate::session::title_of(session);
        rows.push((
            last.at_ms,
            if title.is_empty() {
                "this session".to_string()
            } else {
                format!("this session   {title}")
            },
        ));
    }
    rows.sort_by_key(|row| std::cmp::Reverse(row.0));
    rows.into_iter()
        .take(3)
        // The age is a column, so it is padded: three rows of ragged ages read
        // as three unrelated lines rather than as one timeline.
        .map(|(at, row)| format!("{:<9} {row}", human_age(at, now)))
        .collect()
}
/// `1204` as `1,204`: a file count is read, not abbreviated.
fn thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}
/// What the graph row says, and whether it is there at all.
#[derive(Debug, Clone, Default)]
pub(crate) struct GraphStatus {
    /// Whether there is a graph to query.
    indexed: bool,
    /// Files changed since the last index.
    stale: u64,
    /// An index run has completed (built_at_ms > 0). Distinguishes a
    /// never-indexed workspace from one indexed while empty: the first
    /// must auto-index, the second must not re-index on every landing.
    built: bool,
    /// Files in the graph after the last index.
    files: u64,
    /// Declarations in the graph after the last index.
    symbols: u64,
    /// The staleness sweep hit its cap; the count is a lower bound.
    truncated: bool,
    /// The graph was built from another root; its paths are not this tree.
    wrong_root: bool,
    /// What the header says when this needs a person, with the verb that fixes
    /// it. `None` when there is nothing to act on — decided here, beside the
    /// facts, so the header never has to parse a display string back apart.
    attention: Option<Attention>,
}
/// The graph row, taken from the same `kg status` JSON `--json` prints, plus
/// how long ago the graph was last written.
///
/// The age is the field that makes `/kg index` worth remembering: `12 stale`
/// with no date is a number, `12 stale · 2m old` is a decision.
pub(crate) fn graph_state(ctx: &AppContext) -> GraphStatus {
    let verb = Verb::Kg(KgArgs {
        action: KgCommand::Status,
    });
    match crate::commands::execute(ctx, &verb) {
        Ok(outcome) if outcome.data["indexed"].as_bool().unwrap_or(false) => {
            let stale = outcome.data["stale_files"].as_u64().unwrap_or(0);
            let wrong_root = outcome.data["wrong_root"].as_bool().unwrap_or(false);
            let truncated = outcome.data["truncated"].as_bool().unwrap_or(false);
            let attention = if wrong_root {
                Some(Attention {
                    label: "graph built from another root".to_string(),
                    fix: "/kg index".to_string(),
                })
            } else if stale > 0 {
                Some(Attention {
                    label: format!("graph {stale} stale"),
                    fix: "/kg index".to_string(),
                })
            } else {
                None
            };
            GraphStatus {
                indexed: true,
                stale,
                built: outcome.data["built_at_ms"].as_i64().unwrap_or(0) > 0,
                files: outcome.data["files"].as_u64().unwrap_or(0),
                symbols: outcome.data["symbols"].as_u64().unwrap_or(0),
                truncated,
                wrong_root,
                attention,
            }
        }
        Ok(_) => GraphStatus {
            indexed: false,
            stale: 0,
            built: false,
            files: 0,
            symbols: 0,
            truncated: false,
            wrong_root: false,
            attention: Some(Attention {
                label: "graph not indexed".to_string(),
                fix: "/kg index".to_string(),
            }),
        },
        Err(_) => GraphStatus {
            indexed: false,
            stale: 0,
            built: false,
            files: 0,
            symbols: 0,
            truncated: false,
            wrong_root: false,
            attention: Some(Attention {
                label: "graph unavailable".to_string(),
                fix: "/doctor".to_string(),
            }),
        },
    }
}
/// How long ago a file was written, in the words the fact rows use.
fn file_age(path: &std::path::Path) -> Option<String> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let ms = modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    Some(human_age(ms, now_ms()))
}
/// The context pane: what the vault believes, and who else is in the room.
///
/// Every read is allowed to fail independently; a missing vault must not blank
/// the coordination section, and a stale coordination row must not hide the
/// vault's decisions.
fn context_sources(ctx: &AppContext) -> String {
    let mut out = String::new();

    out.push_str("vault\n");
    match crate::vault::open_existing(ctx) {
        Ok(engine) => {
            match engine.stats() {
                Ok(stats) => out.push_str(&format!(
                    "  {} entities\n  {} facts\n",
                    stats.entities_current, stats.observations_total
                )),
                Err(error) => out.push_str(&format!("  unreadable ({error})\n")),
            }
            match engine.brain_feed() {
                Ok(feed) => {
                    if !feed.decisions.is_empty() {
                        out.push_str("\ndecisions\n");
                        for decision in feed.decisions.iter().take(3) {
                            out.push_str(&format!(
                                "  • {}\n",
                                ellipsize(decision.title.trim(), 22)
                            ));
                        }
                    }
                    if !feed.lessons.is_empty() {
                        out.push_str("\nlessons\n");
                        for lesson in feed.lessons.iter().take(3) {
                            out.push_str(&format!("  • {}\n", ellipsize(lesson.text.trim(), 22)));
                        }
                    }
                    if feed.decisions.is_empty() && feed.lessons.is_empty() {
                        out.push_str("\nno decisions yet\n  /vault remember <name> <fact…>\n");
                    }
                }
                Err(error) => out.push_str(&format!("\nbrain unavailable ({error})\n")),
            }
        }
        Err(_) => out.push_str("  missing\n  /vault init\n"),
    }

    // Coordination is its own database in the state directory — the same one
    // `mn team` reads. Opening is skipped until it exists so a status screen
    // never creates a board as a side effect.
    if ctx.coord_path().exists() {
        out.push_str("\ncoordination\n");
        match memnoth_coord::Coord::open(&ctx.coord_path()) {
            Ok(coord) => match coord.status() {
                Ok(rows) => {
                    let active: Vec<_> = rows.iter().filter(|row| !row.stale).collect();
                    let claims: usize = active.iter().map(|row| row.active_claims.len()).sum();
                    if active.is_empty() {
                        out.push_str("  no sessions\n");
                    } else {
                        out.push_str(&format!(
                            "  {} session(s), {claims} claim(s)\n",
                            active.len()
                        ));
                        for row in active.iter().take(3) {
                            out.push_str(&format!("  • {}\n", ellipsize(row.name.trim(), 22)));
                        }
                    }
                }
                Err(error) => out.push_str(&format!("  unavailable ({error})\n")),
            },
            Err(error) => out.push_str(&format!("  unavailable ({error})\n")),
        }
    }

    out
}
/// File identity for a SQLite database and its WAL/SHM sidecars.
///
/// A write can land only in `-wal` until a checkpoint touches the main file,
/// so the main file's mtime/length alone stays unchanged while the counts move.
fn database_stamp(path: &Path) -> Option<(i64, u128)> {
    let mut found = false;
    let mut latest_mtime = 0i64;
    let mut total_len = 0u128;
    for suffix in ["", "-wal", "-shm"] {
        let mut candidate = path.as_os_str().to_os_string();
        candidate.push(suffix);
        let Ok(metadata) = std::fs::metadata(&candidate) else {
            continue;
        };
        found = true;
        total_len = total_len.saturating_add(metadata.len() as u128);
        if let Ok(modified) = metadata.modified()
            && let Ok(duration) = modified.duration_since(std::time::UNIX_EPOCH)
        {
            latest_mtime = latest_mtime.max(duration.as_nanos().min(i64::MAX as u128) as i64);
        }
    }
    found.then_some((latest_mtime, total_len))
}
/// The pane's vault and coordination sections, cached by both files'
/// identity. Opening the vault and reading its brain feed used to happen on
/// every refresh, including every streamed frame drain; unchanged files now
/// return the cached string instead.
fn context_sources_cached(ctx: &AppContext) -> String {
    type Key = (
        Option<(i64, u128)>,
        Option<(i64, u128)>,
        std::path::PathBuf,
        std::path::PathBuf,
    );
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<(Key, String)>>> =
        std::sync::OnceLock::new();
    let coord_path = ctx.coord_path();
    let key: Key = (
        database_stamp(&ctx.vault_path),
        database_stamp(&coord_path),
        ctx.vault_path.clone(),
        coord_path,
    );
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(cache) = cache.lock()
        && let Some((cached_key, text)) = &*cache
        && *cached_key == key
    {
        return text.clone();
    }
    let text = context_sources(ctx);
    if let Ok(mut cache) = cache.lock() {
        *cache = Some((key, text.clone()));
    }
    text
}
/// The context pane: what the vault believes, and who else is in the room.
///
/// Every read is allowed to fail independently; a missing vault must not blank
/// the coordination section, and a stale coordination row must not hide the
/// vault's decisions.
fn context_pane(ctx: &AppContext, session: &Session) -> String {
    let settings = provider::Settings::load(&ctx.config).map_err(|error| error.to_string());
    context_pane_with_settings(ctx, session, Some(&settings))
}
/// [`context_pane`] with an already-resolved provider settings snapshot, so a
/// UI refresh does not walk the credential store again.
fn context_pane_with_settings(
    ctx: &AppContext,
    session: &Session,
    settings: Option<&Result<provider::Settings, String>>,
) -> String {
    let mut out = context_sources_cached(ctx);
    out.push_str("\nusage\n");
    let model = match settings {
        Some(Ok(settings)) if settings.ready() => settings.model.clone(),
        Some(_) => "local only".to_string(),
        None => match provider::Settings::load(&ctx.config) {
            Ok(settings) if settings.ready() => settings.model,
            _ => "local only".to_string(),
        },
    };
    out.push_str(&format!("  {}\n", ellipsize(&model, 24)));
    if session.receipts.is_empty() {
        out.push_str("  no model turns yet\n");
    } else {
        out.push_str(&format!(
            "  {} turn(s) · {} in · {} out\n",
            session.receipts.len(),
            human_count(session.input_tokens.min(usize::MAX as u64) as usize),
            human_count(session.output_tokens.min(usize::MAX as u64) as usize),
        ));
        match session_cost_micros(ctx, session) {
            // A free model has a price: zero. Saying so beats a prompt to
            // configure rates the provider does not charge.
            Some(0) => out.push_str("  free\n"),
            // Labelled an estimate because the rate is a list price or a
            // configured one, not an invoice: cache reads and provider
            // rounding are not modelled here.
            Some(micros) => out.push_str(&format!(
                "  ~${:.2} (estimate)\n",
                micros as f64 / 1_000_000.0
            )),
            None => out.push_str("  cost unknown — set provider rates\n"),
        }
    }

    out
}
/// Make `switch` the conversation this screen is recording.
///
/// Everything that identifies the session moves together — the name in the
/// header, the resumed flag, the transcript and the panes built from it — so
/// the frame after this cannot describe two conversations at once. The store is
/// the only writer: `/new` writes its file immediately (a session that exists
/// only in memory is a name the picker cannot show), and opening one reads the
/// file rather than trusting the row it was chosen from.
fn switch_session(
    ctx: &AppContext,
    app: &mut App,
    store: &SessionStore,
    session: &mut Session,
    switch: SessionSwitch,
) -> Result<()> {
    // An edit names a row of the conversation being left; carried over, it
    // could match a row of the next one and cut the wrong session.
    if !matches!(switch, SessionSwitch::Rename { .. }) {
        app.pending_edit = None;
        app.pending_fork = None;
    }
    match switch {
        SessionSwitch::New(requested) => {
            let name = if requested.trim().is_empty() {
                store.next_name()
            } else {
                validate_name(&requested)?
            };
            let fresh = store.create(&name)?;
            store.save(&fresh)?;
            *session = fresh;
            app.name = name;
            app.resumed = false;
            app.entries.clear();
            // The Deck is this session's fleet. A child delegated in the old
            // conversation must not follow the person into the new one.
            app.subagents.clear();
            app.delegation_root = None;
            app.focus_agent = None;
            // A fresh conversation has nothing to show yet, so it shows the
            // brief — the same screen a launch gives, naming the new session.
            app.home_visible = true;
            // A conversation the person asked for is a conversation on their
            // dashboard, whether or not a turn has run in it yet.
            crate::report::started(ctx, &app.name, session);
        }
        SessionSwitch::Open(name) => {
            *session = store.load(&name)?;
            app.name = session.id.clone();
            app.resumed = true;
            app.entries.clear();
            app.subagents.clear();
            app.delegation_root = None;
            app.focus_agent = None;
            app.seed(session);
            // The conversation is what was picked, so it is what is shown.
            app.home_visible = false;
            // Resuming a conversation re-posts its own id, so the plane updates
            // the row it already has rather than opening a second one.
            crate::report::started(ctx, &app.name, session);
        }
        SessionSwitch::Rename { from, to } => {
            let renamed = store.rename(&from, &to)?;
            // The file moved, so the writer moves with it: `Session::id` is the
            // file name, and leaving it behind would recreate the old path on
            // the next save.
            let active = app.name == from;
            if active {
                session.id = renamed.clone();
                app.name = renamed.clone();
            }
            // A remote console row is keyed by the old file name; move it too
            // so the next refresh shows the new name instead of the old row.
            crate::report::renamed(
                ctx,
                &from,
                &renamed,
                if active { Some(&*session) } else { None },
            );
            app.push(
                EntryRole::Info,
                format!("renamed \"{from}\" to \"{renamed}\""),
            );
        }
    }
    app.home_reset_cursor();
    app.scroll = 0;
    app.follow = true;
    // A drag from the previous conversation would point at visual rows that no
    // longer exist; drop it with the transcript it belonged to.
    app.reset_selection();
    app.touch_visual();
    refresh(ctx, app, session);
    Ok(())
}
/// Print the boundary once per session, before the first command that has none.
///
/// Once, and not under every command: a warning repeated on each line is one the
/// reader learns to skip, and the answer is the same every time.
fn say_if_unconfined(app: &mut App, confinement: &memnoth_sandbox::Confinement) {
    if confinement.is_enforced() || app.sandbox_notice_shown {
        return;
    }
    app.sandbox_notice_shown = true;
    app.push(EntryRole::Info, confinement.describe());
}
/// Execute a shell command with sandbox policy checking.
fn run_shell(app: &mut App, ctx: &AppContext, cmd: &str) {
    app.push(EntryRole::User, format!("!{}", cmd));

    let decision = match decide_shell(ctx, cmd) {
        Ok(decision) => decision,
        Err(error) => {
            app.push(
                EntryRole::Error,
                format!("sandbox: {error:#}\n  the command was not run"),
            );
            return;
        }
    };

    match decision {
        RuleDecision::Allow { .. } => execute_shell_command(app, ctx, cmd),
        RuleDecision::Deny { reason, rule } => {
            app.push(
                EntryRole::Error,
                format!("denied: {} (rule: {})", reason, rule),
            );
        }
        RuleDecision::Ask {
            reason,
            rule,
            destructive,
            kind,
        } => {
            // Parked for confirmation. The question itself is the modal in
            // `ui::draw`, not a transcript line: a line can scroll away, and a
            // second copy of the same sentence under the box read as noise.
            app.pending_shell = Some(PendingShell {
                command: cmd.to_string(),
                decision: RuleDecision::Ask {
                    reason: reason.clone(),
                    rule: rule.clone(),
                    destructive,
                    kind,
                },
                background: false,
            });
        }
    }
}
