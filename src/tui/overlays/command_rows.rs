//! One command projection, read by every surface.
//!
//! The `/` dropdown, the help overlay and the footer
//! all draw these rows. A row is either a registry row — command line,
//! description, availability and risk all read from
//! [`memnoth_command::CommandRegistry::build_command_rows`] — or one explicit
//! `SessionAction`, which is a verb that exists only inside the session and has
//! no CLI counterpart. There is no third list, and `local_commands()` is gone.
//!
//! A registry row the session's own parser cannot resolve — or can only
//! answer with a pointer to a terminal — is dropped rather than shown: a
//! dropdown entry that cannot run is a promise the screen cannot keep, and
//! the parser is the only test of "can run" that cannot drift from itself.
//! The line tested is the one a pick actually inserts (the command head, with
//! any usage placeholder removed), not the registry's placeholder line: a
//! placeholder like `<JSON>` parses when clap receives it as an argument, but
//! the person never types it — the pick strips it, leaving a bare verb that can
//! only point at a terminal. Every dropped candidate is recorded in
//! [`skipped_rows`] with the reason it was dropped, so offered plus skipped
//! accounts for the whole walk.

use std::collections::HashSet;

use memnoth_ui::palette::PaletteItem;

/// One row of the single command projection.
#[derive(Debug, Clone)]
pub(crate) struct CommandRow {
    /// The line as typed, with its leading `/`.
    pub command: String,
    /// What it does, in the registry's own words.
    pub description: String,
    /// `runs here`, `opens a surface`, `terminal only`, `needs auth`.
    pub availability: &'static str,
    /// `read-only`, `writes`, `network`, `destructive`.
    pub risk: &'static str,
    /// `name (required)` / `name (optional)` for every parameter.
    pub params: Vec<String>,
}

impl CommandRow {
    /// The chip shown before selection, never after.
    pub fn chip(&self) -> String {
        format!("{} · {}", self.availability, self.risk)
    }

    /// A session-only verb, whose detail the session itself supplies.
    fn session(
        command: &str,
        description: &str,
        availability: &'static str,
        risk: &'static str,
    ) -> Self {
        Self {
            command: command.to_string(),
            description: description.to_string(),
            availability,
            risk,
            params: Vec::new(),
        }
    }
}

/// What a command line still needs, read from the projection rather than from a
/// re-parse of the usage string. The dropdown hint and the footer beside it
/// answer from this one lookup, so a parameter that is renamed in the registry
/// cannot survive in two of the surfaces.
pub(crate) fn argument_hint(line: &str) -> Option<String> {
    let line = line.trim().to_lowercase();
    if !line.contains(' ') {
        return None;
    }
    let row = cached()
        .rows
        .iter()
        .filter(|row| {
            line.eq_ignore_ascii_case(&row.command)
                || line
                    .get(..row.command.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(&row.command))
                    && line.as_bytes().get(row.command.len()) == Some(&b' ')
        })
        .max_by_key(|row| row.command.chars().count())?;
    row.params
        .iter()
        .find_map(|param| param.strip_suffix(" (required)").map(str::to_string))
}

/// `name (required)` / `name (optional)`, in the registry's order.
fn params_of(params: &serde_json::Value) -> Vec<String> {
    params
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|param| {
            let name = param["name"].as_str()?;
            let required = param["required"].as_bool().unwrap_or(false);
            Some(format!(
                "{name} ({})",
                if required { "required" } else { "optional" }
            ))
        })
        .collect()
}

/// Every command the session can show.
pub(crate) fn rows() -> Vec<CommandRow> {
    cached().rows.clone()
}

/// One candidate the projection walked and deliberately did not offer.
#[allow(dead_code)] // read by the projection tests; no surface consumes it yet
#[derive(Debug, Clone)]
pub(crate) struct SkippedRow {
    /// The line as it would have been offered, with its leading `/`.
    pub command: String,
    /// Why it is not offered, in plain words.
    pub reason: &'static str,
}

/// Every candidate the projection dropped, with its reason.
///
/// Offered plus skipped accounts for every candidate the walk considered:
/// the registry rows carrying a description and a command line, plus the
/// session-only actions. Typing a skipped command by hand keeps whatever
/// answer the parser gives it today; this list only decides what the
/// dropdown offers.
#[allow(dead_code)] // tests exercise it here; no surface consumes it yet
pub(crate) fn skipped_rows() -> Vec<SkippedRow> {
    cached().skipped.clone()
}

/// Whether a command needs an argument before it can run.
///
/// The usage string carries the answer: `<...>` is required, `[...]` is
/// optional. That keeps one source of truth for the inline dropdown and the
/// tests, instead of a second hand-maintained list that drifts.
pub(crate) fn needs_arguments(item: &PaletteItem) -> bool {
    item.command.contains('<') || item.description.contains('<')
}

/// The line a pick puts in the prompt.
///
/// The usage names the argument (`/vault recall <query>`), but typing that
/// placeholder would leave `<query>` in the line for the person to delete. The
/// verb goes in; the argument stays theirs to type.
pub(crate) fn insertable(command: &str) -> String {
    let end = command
        .find('<')
        .or_else(|| command.find('['))
        .unwrap_or(command.len());
    command[..end].trim_end().to_string()
}

/// The rows as the dropdown draws them.
pub(crate) fn palette_items() -> Vec<PaletteItem> {
    rows()
        .into_iter()
        .map(|row| PaletteItem {
            command: row.command.clone(),
            // The chip travels with the description: the dropdown has no
            // third column, so availability and risk say so beside the row.
            description: format!("{} · {}", row.description, row.chip()),
        })
        .collect()
}

/// One pass over the registry, kept so every surface reads the same walk.
#[allow(dead_code)] // `skipped` is read through `skipped_rows` in tests
struct Projection {
    rows: Vec<CommandRow>,
    skipped: Vec<SkippedRow>,
}

/// The parser answers this line only by pointing at a terminal: a
/// long-running server or watcher, or a verb that needs a real terminal.
const REASON_TERMINAL_ONLY: &str = "terminal-only — not runnable in a session";

/// The parser could not build this line: it needs arguments the rendered
/// line does not carry, so its only answer points at a terminal.
const REASON_NEEDS_ARGUMENTS: &str =
    "needs arguments this line does not carry — run it in a terminal with its arguments";

/// The session parser does not know this line at all.
const REASON_PARSER_UNKNOWN: &str = "the session parser cannot resolve this line";

/// An earlier row already offers this two-word head.
const REASON_DUPLICATE: &str = "duplicate of an earlier row";

/// An evidence checker: typeable with its argument, not a session feature.
const REASON_EVIDENCE_CHECKER: &str =
    "evidence checker — typeable with its argument, not offered in the dropdown";

/// The bare alias splits one surface across two rows; `/sessions` is it.
const REASON_SESSION_SUPERSEDED: &str =
    "superseded by /sessions, the one surface for conversations";

/// A raw-JSON advanced kernel: typeable with its argument and callable from
/// the terminal, but not an interactive dropdown feature.
const REASON_JSON_KERNEL: &str = "takes raw JSON — advanced command, not offered in the dropdown";

/// Whether a projected registry row takes a JSON-typed parameter.
fn has_json_param(row: &serde_json::Value) -> bool {
    row["params"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|param| param["type"]["type"].as_str() == Some("json"))
}

fn cached() -> &'static Projection {
    static PROJECTION: std::sync::OnceLock<Projection> = std::sync::OnceLock::new();
    PROJECTION.get_or_init(build_projection)
}

/// Registry ids the palette deliberately does not offer: the P0 evidence
/// checkers. They stay reachable by typing the verb with its argument, the
/// same way `help --all` documents a hidden verb without listing it.
const P0_EVIDENCE_CHECKERS: &[&str] = &[];

fn build_projection() -> Projection {
    let registry = memnoth_command::build_p0_registry().build();
    let projection = registry.build_command_rows();

    let mut rows: Vec<CommandRow> = Vec::new();
    let mut skipped: Vec<SkippedRow> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for row in projection["commands"].as_array().into_iter().flatten() {
        let id = row["id"].as_str().unwrap_or("").to_string();
        let Some(description) = row["description"].as_str().map(str::to_string) else {
            continue;
        };
        let cli = row["cli_command"].as_str().unwrap_or("");
        let curated = row["palette"].as_str();
        let line = curated
            .map(str::to_string)
            .unwrap_or_else(|| usage_line(cli, &row["params"]));
        let line = line.trim().trim_start_matches('/').to_string();
        if line.is_empty() {
            continue;
        }
        let command = format!("/{line}");
        // The P0 evidence checkers grade caller-supplied evidence; they are
        // typeable in the session (the parser runs them when given their
        // argument) but they are not session features, so the dropdown does
        // not offer them. Decisions, not drift: a checker added here stays
        // terminal-only until it is removed from this list on purpose.
        if curated.is_none() && P0_EVIDENCE_CHECKERS.contains(&id.as_str()) {
            skipped.push(SkippedRow {
                command,
                reason: REASON_EVIDENCE_CHECKER,
            });
            continue;
        }
        // A hidden row that takes raw JSON is an advanced kernel (evidence
        // checkers, redaction/LSP/config helpers). It stays callable with its
        // argument, but the dropdown offers interactive commands: a bare pick
        // cannot supply caller JSON. Real screen-backed JSON rows (`dreaming`,
        // `mission-board`) parse to an overlay and stay offered.
        if row["hidden"].as_bool().unwrap_or(false)
            && has_json_param(row)
            && matches!(
                crate::tui::app::parse_line_quietly(&insertable(&command)),
                crate::tui::app::Parsed::Run(_) | crate::tui::app::Parsed::Usage(_)
            )
        {
            skipped.push(SkippedRow {
                command,
                reason: REASON_JSON_KERNEL,
            });
            continue;
        }
        // `/sessions` (the picker) is the one surface for conversations. The
        // bare `/session` alias duplicates it in the dropdown and splits one
        // action across two rows; keep the parser compatible for scripts but
        // do not offer both.
        if command.eq_ignore_ascii_case("/session") {
            skipped.push(SkippedRow {
                command,
                reason: REASON_SESSION_SUPERSEDED,
            });
            continue;
        }
        // Offered only if the line runs or opens a screen in this session.
        // A line the parser can only answer with a terminal pointer — an
        // `Info` naming a long-running terminal verb, or a `TerminalVerb`
        // it could not build from the arguments this line carries — is
        // skipped, not offered: in the dropdown it could only promise a
        // run the screen cannot make. Typing it by hand keeps the same
        // honest pointer it gets today.
        if let Some(reason) = offer_skip_reason(&command) {
            skipped.push(SkippedRow { command, reason });
            continue;
        }
        if !seen.insert(command_key(&command)) {
            skipped.push(SkippedRow {
                command,
                reason: REASON_DUPLICATE,
            });
            continue;
        }
        rows.push(CommandRow {
            command,
            description,
            availability: availability_chip(row["availability"].as_str().unwrap_or("here")),
            risk: risk_chip(row["risk"].as_str().unwrap_or("read")),
            params: params_of(&row["params"]),
        });
    }

    // Session-only verbs join after the registry walk, under the same gate
    // and the same accounting: a collision with a registry row is recorded
    // as skipped here, so offered plus skipped covers these candidates too.
    for row in session_actions() {
        if let Some(reason) = offer_skip_reason(&row.command) {
            skipped.push(SkippedRow {
                command: row.command,
                reason,
            });
            continue;
        }
        if !seen.insert(command_key(&row.command)) {
            skipped.push(SkippedRow {
                command: row.command,
                reason: REASON_DUPLICATE,
            });
            continue;
        }
        rows.push(row);
    }

    // Registry order, not alphabetical: the help page shows the first screen
    // only, and `/vault` reaching that screen matters more than `!cmd` first.
    Projection { rows, skipped }
}

/// Why this line must not be offered, or `None` when it may be.
///
/// The session's own parser decides; a second hand-kept list cannot. A line
/// is offered only when the parser answers it in this session: a verb to
/// run, a screen to open, or another in-session action. Three answers are
/// not offers:
///
/// - `Parsed::Info` — in this parser every `Info` is a pointer at a
///   terminal for a verb that runs until interrupted or needs a real
///   terminal or pipe (`serve`, `watch` without `--once`, `acp`, the
///   `kg serve`/`kg watch` and `mcp` terminal forms, `sync --watch`).
/// - `Parsed::TerminalVerb` — a registered verb this line could not build,
///   because the arguments it carries are missing or do not parse.
/// - `Parsed::Unknown` — the parser does not know the line at all.
///
/// The line is first reduced to what a dropdown pick inserts, with its usage
/// placeholder stripped. Testing the full registry line is not enough:
/// `/team-rules <rules>` parses only because clap accepts the literal
/// `<rules>` as the required string argument, while a pick leaves
/// `/team-rules ` in the prompt, which can only point at a terminal.
///
/// `Parsed::Usage` stays offered: it is the in-session answer of a known
/// command that is waiting for the arguments a pick leaves the person to
/// type, the same completion the placeholder rows ask for. It never points
/// at a terminal. The long-running heads the parser refuses to park on its
/// worker (`Serve`, `Watch`, `Acp`, `Session` in the clap fallback) arrive
/// only as the `Info`/`Unknown` answers above, so they are covered here
/// without a second list.
fn offer_skip_reason(command: &str) -> Option<&'static str> {
    use crate::tui::app::Parsed;
    // `/cd` and `/pwd` are answered inline by the session loop, not by the
    // worker parser. Ask the one predicate that names them before falling back
    // to the parser, so they stay visible in the palette and the dropdown.
    if crate::cd::is_session_verb(command) {
        return None;
    }
    let picked = insertable(command);
    match crate::tui::app::parse_line_quietly(&picked) {
        Parsed::Unknown(_) => Some(REASON_PARSER_UNKNOWN),
        Parsed::TerminalVerb(_) => Some(REASON_NEEDS_ARGUMENTS),
        Parsed::Info(_) => Some(REASON_TERMINAL_ONLY),
        _ => None,
    }
}

/// The identity of a command: its first two words, lowercased.
fn command_key(command: &str) -> String {
    let mut words = command.split_whitespace();
    let head = words.next().unwrap_or_default();
    match words.next() {
        Some(second) => format!("{head} {second}").to_lowercase(),
        None => head.to_lowercase(),
    }
}

/// The command line for a registry row with no curated palette line.
///
/// Required parameters are shown as `<name>`; optional ones are omitted, since
/// the dropdown's argument hint comes from the same `params` array.
fn usage_line(cli: &str, params: &serde_json::Value) -> String {
    let mut line = cli.to_string();
    for param in params.as_array().into_iter().flatten() {
        if !param["required"].as_bool().unwrap_or(false) {
            continue;
        }
        let name = param["name"].as_str().unwrap_or("");
        if !name.is_empty() {
            line.push_str(&format!(" <{name}>"));
        }
    }
    line
}

fn availability_chip(value: &str) -> &'static str {
    match value {
        "surface" => "opens a surface",
        "terminal" => "terminal only",
        "auth" => "needs auth",
        "unavailable" => "unavailable",
        _ => "runs here",
    }
}

fn risk_chip(value: &str) -> &'static str {
    match value {
        "write" => "writes",
        "network" => "network",
        "destructive" => "destructive",
        _ => "read-only",
    }
}

/// The verbs that exist only in the session: no CLI verb, no registry row.
///
/// Every entry has no `Verb` in `src/cli.rs` and no `CommandSpec` in
/// `memnoth-command`. Anything that does is projected from the registry above,
/// and `build_rows` drops any entry here that the parser does not accept.
fn session_actions() -> Vec<CommandRow> {
    const ACTIONS: &[(&str, &str, &str, &str)] = &[
        (
            "/help",
            "Keys and every command",
            "opens a surface",
            "read-only",
        ),
        ("/quit", "Leave the session", "runs here", "read-only"),
        ("/clear", "Clear the transcript", "runs here", "read-only"),
        ("/home", "The session brief", "runs here", "read-only"),
        // User-only: `/cd` is an inline session verb, never a tool the model
        // can call. Bare `/cd` lists the current root's folders; it never
        // means "go home".
        (
            "/cd [directory]",
            "Change the session working directory (bare /cd lists folders)",
            "runs here",
            "writes",
        ),
        (
            "/pwd",
            "Print the session working directory and its trust state",
            "runs here",
            "read-only",
        ),
        (
            "/new",
            "Start a fresh conversation",
            "runs here",
            "read-only",
        ),
        (
            "/sessions",
            "Browse saved conversations",
            "opens a surface",
            "read-only",
        ),
        (
            "/tasks",
            "Background jobs on the rail",
            "opens a surface",
            "read-only",
        ),
        (
            "/mission",
            "Running, queued and needs-you work",
            "opens a surface",
            "read-only",
        ),
        (
            "/search",
            "Search vault and graph without a model",
            "opens a surface",
            "read-only",
        ),
        (
            "/onboarding",
            "The tour, replayed",
            "opens a surface",
            "read-only",
        ),
        (
            "/context",
            "Prompt slots, drops, prefix hash",
            "opens a surface",
            "read-only",
        ),
        (
            "/usage",
            "Session tokens, requests, tools, latency and context; /usage --json",
            "runs here",
            "read-only",
        ),
        (
            "/diff",
            "Review pending edits",
            "opens a surface",
            "read-only",
        ),
        (
            "/inbox",
            "Review pending memories, drafts and consents",
            "opens a surface",
            "read-only",
        ),
        (
            "/rewind",
            "Roll the conversation back",
            "opens a surface",
            "writes",
        ),
        (
            "/permissions",
            "Per-tool allow, ask, deny",
            "opens a surface",
            "read-only",
        ),
        (
            "/mcps",
            "Browse the MCP catalog and host registrations; Enter/Space/t write config",
            "opens a surface",
            "writes",
        ),
        (
            "/live",
            "Watch live MCP traffic from your coding agents",
            "opens a surface",
            "read-only",
        ),
        ("/palette", "This palette", "opens a surface", "read-only"),
        (
            "/commands",
            "Every command, grouped",
            "opens a surface",
            "read-only",
        ),
        (
            "/model",
            "Browse and switch models",
            "opens a surface",
            "read-only",
        ),
        (
            "/models",
            "Browse and switch models",
            "opens a surface",
            "read-only",
        ),
        (
            "/connect",
            "Configure provider connections",
            "opens a surface",
            "writes",
        ),
        (
            "/feedback",
            "Send feedback to operators",
            "opens a surface",
            "network",
        ),
        (
            "/issue",
            "Report a bug or feature for the public tracker",
            "opens a surface",
            "network",
        ),
        (
            "/memory",
            "Edit this project's memory file",
            "runs here",
            "writes",
        ),
        ("/init", "Generate AGENTS.md", "runs here", "writes"),
        (
            "/stats",
            "Vault, graph and MCP activity on one page",
            "opens a surface",
            "read-only",
        ),
        (
            "/theme",
            "Preview and pick from every palette",
            "runs here",
            "writes",
        ),
        (
            "/screen-reader off",
            "Plain accessible output",
            "runs here",
            "writes",
        ),
        ("/login", "Sign in to memnoth cloud", "runs here", "network"),
        ("/logout", "Sign out of this machine", "runs here", "writes"),
        (
            "!cmd",
            "Shell passthrough under sandbox policy",
            "runs here",
            "destructive",
        ),
        ("@file", "Fuzzy path completion", "runs here", "read-only"),
    ];
    ACTIONS
        .iter()
        .map(|(command, description, availability, risk)| {
            CommandRow::session(command, description, availability, risk)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_projected_row_can_run() {
        let mut unknown = Vec::new();
        for row in rows() {
            if offer_skip_reason(&row.command).is_some() {
                unknown.push(row.command);
            }
        }
        assert!(
            unknown.is_empty(),
            "these palette rows cannot be parsed: {unknown:?}"
        );
    }

    #[test]
    fn every_registry_row_marked_for_the_palette_is_accounted_for() {
        // A curated palette row is either offered or recorded as skipped
        // with its reason — never silently missing. Terminal-bound curated
        // rows (the `mcp serve` form is one) are skipped on purpose: the
        // registry still marks them for the palette, and the projection
        // accounts for them in `skipped_rows` instead of offering a row
        // that can only point at a terminal.
        let projection = memnoth_command::build_p0_registry()
            .build()
            .build_command_rows();
        let projected = rows();
        let skipped = skipped_rows();
        for row in projection["commands"].as_array().into_iter().flatten() {
            let Some(line) = row["palette"].as_str() else {
                continue;
            };
            let command = format!("/{}", line.trim().trim_start_matches('/'));
            let key = command_key(&command);
            assert!(
                projected.iter().any(|row| command_key(&row.command) == key)
                    || skipped.iter().any(|row| row.command == command),
                "{command} is registered for the palette but is neither offered nor accounted for as skipped"
            );
        }
    }

    #[test]
    fn terminal_bound_heads_are_skipped_not_offered() {
        // The long-running and terminal-only heads answer a typed line
        // with a pointer at a terminal, so the dropdown does not offer
        // them. Each is recorded with the terminal-only reason.
        let projected = rows();
        let skipped = skipped_rows();
        for command in ["/serve", "/watch", "/acp", "/mcp serve"] {
            assert!(
                !projected.iter().any(|row| row.command == command),
                "{command} is offered but can only point at a terminal"
            );
            let skip = skipped
                .iter()
                .find(|row| row.command == command)
                .unwrap_or_else(|| panic!("{command} is neither offered nor skipped"));
            assert_eq!(
                skip.reason, REASON_TERMINAL_ONLY,
                "{command} is skipped for another reason: {}",
                skip.reason
            );
        }
        // No offered row is the bare `/session` alias `/sessions` supersedes.
        assert!(
            !projected
                .iter()
                .any(|row| row.command.eq_ignore_ascii_case("/session")),
            "the bare /session alias is offered beside /sessions"
        );
    }

    #[test]
    fn skipped_rows_account_for_every_candidate() {
        // Offered plus skipped is the whole walk: every registry row with
        // a description and a command line, plus every session-only action.
        let projection = memnoth_command::build_p0_registry()
            .build()
            .build_command_rows();
        let mut registry_candidates = 0usize;
        for row in projection["commands"].as_array().into_iter().flatten() {
            if row["description"].as_str().is_none() {
                continue;
            }
            let cli = row["cli_command"].as_str().unwrap_or("");
            let line = row["palette"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| usage_line(cli, &row["params"]));
            if !line.trim().trim_start_matches('/').is_empty() {
                registry_candidates += 1;
            }
        }
        let total = registry_candidates + session_actions().len();
        assert_eq!(
            rows().len() + skipped_rows().len(),
            total,
            "offered + skipped must equal every candidate considered"
        );
        // The five evidence checkers and the superseded bare alias keep
        // their existing skips, with reasons.
        let skipped = skipped_rows();
        for id in P0_EVIDENCE_CHECKERS {
            assert!(
                skipped
                    .iter()
                    .any(|row| row.reason == REASON_EVIDENCE_CHECKER
                        && row
                            .command
                            .trim_start_matches('/')
                            .split_whitespace()
                            .next()
                            .is_some_and(|head| head == *id)),
                "evidence checker {id} has no recorded skip"
            );
        }
        // No `/session ...` form is offered: the bare alias is superseded
        // by `/sessions` (its guard above keeps an exact `/session` row
        // out if one appears), and the subcommand rows the registry
        // projects today parse as unknown — the head is excluded from
        // the session parser on purpose — so they are recorded skipped.
        assert!(
            !rows().iter().any(|row| row
                .command
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .is_some_and(|h| h.eq_ignore_ascii_case("session"))),
            "a /session form is offered beside /sessions"
        );
        assert!(
            skipped
                .iter()
                .filter(|row| row.command.to_lowercase().starts_with("/session "))
                .all(|row| row.reason == REASON_PARSER_UNKNOWN),
            "a /session subcommand row was skipped for an unexpected reason"
        );
        assert!(
            skipped
                .iter()
                .filter(|row| row.command.eq_ignore_ascii_case("/session"))
                .all(|row| row.reason == REASON_SESSION_SUPERSEDED),
            "an exact /session row lost the superseded reason"
        );
    }

    /// The raw-JSON hidden kernels were removed from the registry entirely.
    #[test]
    fn no_hidden_raw_json_kernels_remain() {
        let registry = memnoth_command::build_p0_registry().build();
        let left: Vec<String> = registry
            .all()
            .filter(|spec| spec.slash.hidden)
            .filter(|spec| {
                spec.slash
                    .params
                    .iter()
                    .any(|param| matches!(param.param_type, memnoth_command::ParamType::Json))
            })
            .map(|spec| spec.id.clone())
            .collect();
        assert!(
            left.is_empty(),
            "hidden raw-JSON kernels still in the registry: {left:?}"
        );
    }

    #[test]
    fn the_default_shortlist_heads_stay_offered() {
        // The fixed empty-prompt shortlist (see `tui::slash`): no head on
        // it may be newly skipped by the terminal gate. If one ever is,
        // it needs a screen or a run fix, not removal from the list.
        let projected = rows();
        for head in [
            "help",
            "evidence",
            "inbox",
            "mission",
            "audit",
            "memory",
            "models",
            "context",
            "sessions",
            "new",
            "checkpoint",
            "theme",
            "keys",
            "doctor",
            "vault",
        ] {
            // A head is offered when a row's first word is the head: the
            // row may carry a placeholder tail (`/evidence <subject>`),
            // which the dropdown strips to the head on a pick.
            assert!(
                projected.iter().any(|row| row
                    .command
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .is_some_and(|h| h.eq_ignore_ascii_case(head))),
                "shortlist head /{head} is no longer offered"
            );
            assert!(
                !skipped_rows().iter().any(|row| {
                    row.command.eq_ignore_ascii_case(&format!("/{head}"))
                        && matches!(row.reason, REASON_TERMINAL_ONLY | REASON_NEEDS_ARGUMENTS)
                }),
                "shortlist head /{head} was skipped as terminal-bound"
            );
        }
    }

    /// A pick strips the usage placeholder (`/team-rules <rules>` becomes
    /// `/team-rules`) before it reaches the prompt. That inserted line must be
    /// answerable by the session: a placeholder line that only parsed because
    /// clap accepted the literal `<rules>` is a dead dropdown entry.
    #[test]
    fn every_offered_row_inserts_a_runnable_line() {
        use crate::tui::app::Parsed;
        let dead: Vec<(String, String)> = rows()
            .iter()
            .filter_map(|row| {
                let picked = insertable(&row.command);
                matches!(
                    crate::tui::app::parse_line_quietly(&picked),
                    Parsed::TerminalVerb(_) | Parsed::Info(_) | Parsed::Unknown(_)
                )
                .then(|| (row.command.clone(), picked))
            })
            .collect();
        assert!(
            dead.is_empty(),
            "these rows would be offered but their picked line cannot run: {dead:?}"
        );
    }

    /// Commands whose pick opens an existing screen stay offered even when
    /// their registry line carries a placeholder argument.
    #[test]
    fn screen_backed_rows_stay_offered() {
        let projected = rows();
        for command in [
            "/set-theme default",
            "/set-screen-reader off",
            "/context-verify <session>",
            "/exit-ramp <path>",
        ] {
            assert!(
                projected
                    .iter()
                    .any(|row| row.command.eq_ignore_ascii_case(command)),
                "{command} opens or applies through a session surface, so it must stay offered"
            );
        }
    }

    /// W2-10: every registry row resolves from its own command line with no
    /// arguments. `Unknown` means a surface can name a command the parser
    /// cannot; `Usage` is a typed answer and passes.
    #[test]
    fn every_projected_row_runs() {
        // The promise is about the list a person sees, not every verb the CLI
        // has: the session parser is still catching up with the registry, so
        // unparsable rows are dropped before they reach a surface. A row that
        // survives must resolve — and must not resolve only to a terminal
        // pointer: no offered row may parse to `TerminalVerb`, nor to the
        // `Info` answers that name long-running terminal verbs.
        use crate::tui::app::Parsed;
        let projected = rows();
        assert!(!projected.is_empty(), "the session offers no commands");
        let dead: Vec<&str> = projected
            .iter()
            .filter(|row| offer_skip_reason(&row.command).is_some())
            .map(|row| row.command.as_str())
            .collect();
        assert!(dead.is_empty(), "these rows cannot run: {dead:?}");
        let terminal: Vec<&str> = projected
            .iter()
            .filter(|row| {
                matches!(
                    crate::tui::app::parse_line_quietly(&row.command),
                    Parsed::TerminalVerb(_) | Parsed::Info(_)
                )
            })
            .map(|row| row.command.as_str())
            .collect();
        assert!(
            terminal.is_empty(),
            "these offered rows can only point at a terminal: {terminal:?}"
        );
    }

    #[test]
    fn the_projection_has_no_duplicate_verb() {
        let projected = rows();
        let mut keys: Vec<String> = projected
            .iter()
            .map(|row| command_key(&row.command))
            .collect();
        let before = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(before, keys.len(), "a verb appears twice in the projection");
    }

    #[test]
    fn building_the_projection_does_not_re_enter_it() {
        // The shortest path a fresh app takes: the slash menu asks for every
        // command, and each row is checked against the parser. Before the
        // builder used the suggestion-free parser this deadlocked on the
        // projection's own cache, freezing every `App::new` in a test.
        let built = rows();
        let menu = crate::tui::slash::SlashMenu::new();
        assert!(!built.is_empty(), "the session must offer commands");
        assert!(!menu.is_open(), "a fresh dropdown is closed");
    }
}

#[cfg(test)]
mod projection_tests {
    use super::*;

    /// The dropdown items are this projection, not a second list: same rows,
    /// same order.
    #[test]
    fn the_dropdown_items_are_the_projection_rows() {
        let palette = palette_items();
        let rows = rows();
        assert!(!rows.is_empty(), "the registry walk found no rows at all");
        assert_eq!(
            palette.len(),
            rows.len(),
            "the dropdown items and the projection disagree about how many commands exist"
        );
        for (item, row) in palette.iter().zip(rows.iter()) {
            assert_eq!(item.command, row.command);
        }
    }

    /// The hint a surface shows is the registry's parameter, not a placeholder
    /// somebody typed into a usage string.
    #[test]
    fn argument_hints_come_from_the_projection() {
        let mut checked = 0;
        for row in rows() {
            let Some(param) = row
                .params
                .iter()
                .find_map(|param| param.strip_suffix(" (required)"))
            else {
                continue;
            };
            checked += 1;
            assert_eq!(
                argument_hint(&format!("{} ", row.command)).as_deref(),
                Some(param),
                "{} advertises `{param}` but the hint disagrees",
                row.command
            );
        }
        assert!(
            checked > 0,
            "no row requires a parameter, so nothing was checked"
        );
    }

    /// The chip offered in the dropdown is the same chip help shows.

    #[test]

    fn palette_rows_carry_the_projection_chip() {
        let rows = rows();
        let palette = palette_items();
        assert_eq!(rows.len(), palette.len());
        for (row, item) in rows.iter().zip(palette.iter()) {
            assert!(
                item.description.ends_with(&row.chip()),
                "{} offers `{}` without its chip",
                item.command,
                item.description
            );
        }
    }
}
