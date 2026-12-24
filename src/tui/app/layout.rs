fn short_path(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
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
fn clip_plain(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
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
/// Join every remaining word with one space. Slash commands are split on
/// whitespace, but a project or team name is not one word; keeping only the
/// first token silently created a project called `My`.
fn joined_words(words: &[String]) -> Option<String> {
    let joined = words.join(" ").trim().to_string();
    (!joined.is_empty()).then_some(joined)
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
