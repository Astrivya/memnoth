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
/// Plain text search results as one answer, with the empty case said plainly.
///
/// Both halves are reported even when one fails: a missing vault must not hide
/// what the graph found, and vice versa.
pub fn combined_search_answer(
    vault: &Result<Value, String>,
    graph: &Result<Value, String>,
    graph_built: bool,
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
        return if graph_built {
            "Nothing in the vault or the code graph matches that.\n\
             Record what you know with `memnoth vault remember <name> <fact…>`."
                .to_string()
        } else {
            "Nothing in the vault or the code graph matches that.\n\
             Build the graph with `memnoth kg index`, or record what you know with\n\
             `memnoth vault remember <name> <fact…>`."
                .to_string()
        };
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
