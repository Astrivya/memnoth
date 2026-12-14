//! Wave-6 HA-15 — Session lifecycle core: continue, fork/branch, and a
//! torn-tail tolerant load for an append-shaped session file.
//!
//! [`continue_from`] is the pure half of `--continue`: given the file
//! the caller resolved, it names the last turn to continue from.
//! [`fork`] copies a session under a new id without touching the
//! original. [`load_lenient`] recovers the intact prefix of a file
//! whose final record was cut off mid-write, and counts what it
//! dropped instead of discarding the whole conversation.
//!
//! [`run`] is the JSON-shaped receipt entry point. Resuming a
//! session that was not supplied is refused by name — a missing
//! resume never fabricates an empty session.
//!
//! Pure: no files, no network, no clock. Resolving which file is
//! newest, and reading it from disk, belong to the caller.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-session-lifecycle/1";

/// One session file: an id and its turns, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionFile {
    /// The session's id — the name a resume asks for.
    pub id: String,
    /// Turn identifiers or records, oldest first.
    pub turns: Vec<String>,
}

impl SessionFile {
    /// Read a [`SessionFile`] from `{"id", "turns"}` (`name` accepted
    /// for `id`, `turns` absent meaning no turns yet). A missing or
    /// blank id, or a turn that is not a string, is an error rather
    /// than a default: a file without an identity cannot be resumed
    /// or forked by name.
    pub fn from_value(value: &Value) -> Result<Self> {
        let id = value
            .get("id")
            .or_else(|| value.get("name"))
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| anyhow!("session.id must be a non-empty string"))?
            .to_string();
        let turns = match value.get("turns") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    item.as_str()
                        .map(str::to_string)
                        .ok_or_else(|| anyhow!("session.turns[{index}] must be a string"))
                })
                .collect::<Result<Vec<String>>>()?,
            Some(_) => return Err(anyhow!("session.turns must be an array of strings")),
        };
        Ok(Self { id, turns })
    }
}

/// The turn a `--continue` resumes after: the last turn in the file,
/// or `None` for a session with no turns yet — an honest empty, not
/// an invented turn.
pub fn continue_from(s: &SessionFile) -> Option<String> {
    s.turns.last().cloned()
}

/// Fork `s` under `new_id`: the copy carries every turn, deeply
/// cloned, so appending to the fork can never rewrite the original.
/// The original is borrowed, not consumed, and is left untouched.
pub fn fork(s: &SessionFile, new_id: &str) -> SessionFile {
    SessionFile {
        id: new_id.to_string(),
        turns: s.turns.clone(),
    }
}

/// Whether a line looks like a JSON record cut off mid-write: it
/// opens like JSON but does not parse. Plain turn strings do not
/// open like JSON and are never judged torn by this test.
fn is_torn_record(line: &str) -> bool {
    let trimmed = line.trim();
    matches!(trimmed.chars().next(), Some('{' | '[' | '"'))
        && serde_json::from_str::<Value>(trimmed).is_err()
}

/// Load file lines tolerantly, returning the recovered prefix and
/// the number of lines skipped.
///
/// The intact prefix is kept verbatim. The first torn record — a
/// JSON-shaped line that does not parse, which is what a write cut
/// off mid-line leaves behind — ends the prefix: that line and
/// every later non-blank line are counted as skipped, so a torn
/// final line costs exactly the damaged tail and nothing before
/// it. Blank lines are ignored and never counted.
pub fn load_lenient(lines: &[String]) -> (Vec<String>, usize) {
    let mut kept: Vec<String> = Vec::new();
    let mut skipped: usize = 0;
    let mut torn = false;
    for line in lines {
        if torn {
            if !line.trim().is_empty() {
                skipped += 1;
            }
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        if is_torn_record(line) {
            torn = true;
            skipped += 1;
            continue;
        }
        kept.push(line.clone());
    }
    (kept, skipped)
}

/// The requested action: `action` (or `op`), defaulting to
/// `continue`. A present but non-string or blank action is an error.
fn action_field(args: &Value) -> Result<String> {
    match args.get("action").or_else(|| args.get("op")) {
        None => Ok("continue".to_string()),
        Some(value) => {
            let action = value
                .as_str()
                .map(str::trim)
                .filter(|action| !action.is_empty())
                .ok_or_else(|| anyhow!("'action' must be a non-empty string"))?;
            Ok(action.to_string())
        }
    }
}

/// The first non-empty string among `names`, if any.
fn first_string_field<'a>(args: &'a Value, names: &[&str]) -> Option<&'a str> {
    names.iter().find_map(|name| {
        args.get(*name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    })
}

/// The supplied session, or a refusal. A resume (or continue, or
/// fork) of a session that was not supplied names the missing id
/// when the caller gave one, and creates nothing.
fn require_session(args: &Value, verb: &str) -> Result<SessionFile> {
    if let Some(session) = args.get("session").filter(|value| !value.is_null()) {
        return SessionFile::from_value(session);
    }
    match first_string_field(args, &["resume", "name", "target", "target_id", "id"]) {
        Some(target) => Err(anyhow!(
            "no session named \"{target}\": {verb} of a missing session is refused, not created"
        )),
        None => Err(anyhow!(
            "no session supplied: {verb} of a missing session is refused, not created"
        )),
    }
}

/// The id a fork is written under (`new_id`, or a named alias).
fn new_id_field(args: &Value) -> Result<String> {
    match args.get("new_id") {
        Some(Value::Null) | None => {
            first_string_field(args, &["fork_to", "branch_to", "to", "name"])
                .map(str::to_string)
                .ok_or_else(|| anyhow!("'new_id' must be a non-empty string for fork"))
        }
        Some(value) => value
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .ok_or_else(|| anyhow!("'new_id' must be a non-empty string for fork")),
    }
}

/// Read the required `lines` array of strings for a lenient load.
fn lines_field(args: &Value) -> Result<Vec<String>> {
    let items = args
        .get("lines")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("'lines' must be an array of strings"))?;
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| anyhow!("lines[{index}] must be a string"))
        })
        .collect()
}

/// CLI-shaped entry point, dispatching on `action`:
///
/// * `continue` (the default; `resume` accepted): requires a
///   `session` object. The receipt names the session and the last
///   turn it continues from — `null` when the session has no turns.
///   A missing session is refused by name, never created.
/// * `fork` (`branch` accepted): requires `session` and a non-empty
///   `new_id`. The receipt carries the copy under its new id and the
///   source id it was copied from; the source is not mutated.
/// * `load_lenient` (`load` accepted): requires a `lines` array of
///   strings. The receipt carries the recovered prefix and the
///   `skipped` count, with `torn_tail` true exactly when lines were
///   dropped.
///
/// Wrongly typed fields are an error. An unknown action is an error
/// naming the actions accepted.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        return Err(anyhow!("'args' must be a JSON object"));
    }
    let action = action_field(args)?;
    match action.as_str() {
        "continue" | "resume" => {
            let session = require_session(args, "resume")?;
            let last_turn = continue_from(&session);
            let count = session.turns.len();
            Ok(json!({
                "schema": SCHEMA,
                "action": "continue",
                "id": session.id,
                "session_id": session.id,
                "turns": session.turns,
                "count": count,
                "turn_count": count,
                "last_turn": last_turn.clone(),
                "continue_from": last_turn,
            }))
        }
        "fork" | "branch" => {
            let source = require_session(args, "fork")?;
            let forked = fork(&source, &new_id_field(args)?);
            let last_turn = continue_from(&forked);
            let count = forked.turns.len();
            Ok(json!({
                "schema": SCHEMA,
                "action": action,
                "id": forked.id,
                "session_id": forked.id,
                "source_id": source.id,
                "turns": forked.turns,
                "count": count,
                "turn_count": count,
                "last_turn": last_turn.clone(),
                "continue_from": last_turn,
            }))
        }
        "load" | "load_lenient" => {
            let (turns, skipped) = load_lenient(&lines_field(args)?);
            let count = turns.len();
            Ok(json!({
                "schema": SCHEMA,
                "action": "load_lenient",
                "turns": turns,
                "count": count,
                "turn_count": count,
                "skipped": skipped,
                "torn_tail": skipped > 0,
                "truncated_tail": skipped > 0,
            }))
        }
        other => Err(anyhow!(
            "unknown action '{other}': expected 'continue', 'fork', or 'load_lenient'"
        )),
    }
}
