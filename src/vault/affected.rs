//! `memnoth vault affected <name>` — what happened while an old belief stood.
//!
//! Correcting a belief fixes the next answer. It does not find the commits and
//! chats made while the old one was current. This verb takes each superseded
//! version of a belief and lists what mentions it from inside that version's
//! window.
//!
//! A mention in the window is a lead, not proof: nothing here shows that the
//! work *relied* on the belief, so the output says "possibly affected". What
//! could not be searched is reported as unavailable, never as an empty list.
//!
//! Read-only: it runs `git log` on the current branch and reads session files.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};
use memnoth_session::{Role, Session};
use regex::{Regex, RegexBuilder};
use serde_json::{Value, json};

use crate::context::AppContext;
use crate::output::{ErrorOutcome, ExitCode, Outcome, rfc3339};
use crate::session::SessionStore;

/// Separates `git log` fields; it cannot appear in a subject or a path.
const FIELD: char = '\u{1f}';
/// Starts each commit in `git log` output.
const RECORD: char = '\u{1e}';

/// A belief that is no longer current.
#[derive(Debug, PartialEq)]
struct Outdated {
    entity_id: i64,
    summary: String,
    from: i64,
    to: i64,
    reason: Option<String>,
}

/// The superseded versions in a `vault history` chain, and the current text.
///
/// A version that says the same as the current one (a rename, a confidence
/// change) is not outdated, and one with no text has nothing to be wrong.
fn outdated_versions(versions: &[Value]) -> (Vec<Outdated>, Option<String>) {
    let text = |version: &Value| {
        version["summary"]
            .as_str()
            .or_else(|| version["snapshot"]["summary"].as_str())
            .map(str::trim)
            .filter(|summary| !summary.is_empty())
            .map(str::to_string)
    };
    let current = versions
        .iter()
        .rev()
        .find(|version| version["valid_to"].is_null())
        .and_then(text);
    let mut outdated: Vec<Outdated> = Vec::new();
    for version in versions {
        let (Some(to), Some(from), Some(summary)) = (
            version["valid_to"].as_i64(),
            version["valid_from"].as_i64(),
            text(version),
        ) else {
            continue;
        };
        if to <= from || current.as_deref() == Some(summary.as_str()) {
            continue;
        }
        let found = Outdated {
            entity_id: version["entity_id"].as_i64().unwrap_or(0),
            summary,
            from,
            to,
            reason: version["change_reason"].as_str().map(str::to_string),
        };
        // The live row and its journal snapshot can both survive the merge.
        match outdated
            .iter_mut()
            .find(|kept| kept.entity_id == found.entity_id && kept.to == found.to)
        {
            Some(kept) => {
                kept.from = kept.from.min(found.from);
                kept.reason = kept.reason.take().or(found.reason);
            }
            None => outdated.push(found),
        }
    }
    (outdated, current)
}

/// One term as a pattern that matches it however code spells it: `session-ttl`
/// also finds `session_ttl`, `sessionTtl` and `session ttl`, but `auth` does
/// not find `author`. The syntax is shared by POSIX (git) and `regex`.
fn pattern(term: &str) -> Option<String> {
    let mut words: Vec<String> = Vec::new();
    let mut previous_lower = false;
    let mut open = false;
    for ch in term.chars() {
        if !ch.is_alphanumeric() {
            open = false;
            previous_lower = false;
            continue;
        }
        if !open || (ch.is_uppercase() && previous_lower) {
            words.push(String::new());
            open = true;
        }
        if let Some(word) = words.last_mut() {
            word.push(ch);
        }
        previous_lower = ch.is_lowercase() || ch.is_numeric();
    }
    (!words.is_empty())
        .then(|| format!("(^|[^[:alnum:]]){}([^[:alnum:]]|$)", words.join("[-_ ./]?")))
}

fn git(root: &Path, args: &[String]) -> Result<String> {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .context("run git")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Commits on the current branch inside the window that mention a term, newest
/// first, each with where the mention is.
fn commits(
    root: &Path,
    patterns: &[String],
    matcher: &Regex,
    version: &Outdated,
) -> Result<Vec<Value>> {
    let window = [
        "log".to_string(),
        "--no-merges".to_string(),
        "--no-color".to_string(),
        "--name-only".to_string(),
        "--no-renames".to_string(),
        "--regexp-ignore-case".to_string(),
        "--extended-regexp".to_string(),
        format!("--since=@{}", version.from.div_euclid(1000)),
        format!("--until=@{}", version.to.div_euclid(1000)),
        format!("--format={RECORD}%H{FIELD}%ct{FIELD}%s{FIELD}%b{FIELD}"),
    ];
    let everything = git(root, &window)?;
    // A diff search costs a diff per commit, so it runs only over the window.
    let mut in_code: Vec<String> = Vec::new();
    for pattern in patterns {
        let mut args = window.to_vec();
        args.push(format!("-G{pattern}"));
        in_code.extend(parse_log(&git(root, &args)?).map(|commit| commit.hash.to_string()));
    }

    let mut found = Vec::new();
    for commit in parse_log(&everything) {
        let mut mentioned_in = Vec::new();
        if matcher.is_match(commit.subject) || matcher.is_match(commit.body) {
            mentioned_in.push("message");
        }
        if commit.files.iter().any(|file| matcher.is_match(file)) {
            mentioned_in.push("path");
        }
        if in_code.iter().any(|hash| hash == commit.hash) {
            mentioned_in.push("code");
        }
        if !mentioned_in.is_empty() {
            found.push(json!({
                "commit": commit.hash,
                "committed_at": commit.at_ms,
                "subject": commit.subject,
                "files": commit.files,
                "mentioned_in": mentioned_in,
            }));
        }
    }
    Ok(found)
}

struct Commit<'a> {
    hash: &'a str,
    at_ms: i64,
    subject: &'a str,
    body: &'a str,
    files: Vec<&'a str>,
}

fn parse_log(log: &str) -> impl Iterator<Item = Commit<'_>> {
    log.split(RECORD).filter_map(|record| {
        let mut fields = record.splitn(5, FIELD);
        Some(Commit {
            hash: fields.next().filter(|hash| !hash.trim().is_empty())?,
            at_ms: fields.next()?.parse::<i64>().ok()? * 1000,
            subject: fields.next()?,
            body: fields.next()?,
            files: fields
                .next()?
                .lines()
                .filter(|line| !line.is_empty())
                .collect(),
        })
    })
}

/// Chats with a message in the window that mentions a term. The count is
/// reported and the text is not: a chat can hold anything.
fn chats(sessions: &[(String, Session)], matcher: &Regex, version: &Outdated) -> Vec<Value> {
    sessions
        .iter()
        .filter_map(|(name, session)| {
            let mentions = session
                .messages
                .iter()
                .filter(|message| matches!(message.role, Role::User | Role::Assistant))
                .filter(|message| (version.from..version.to).contains(&message.at_ms))
                .filter(|message| matcher.is_match(&message.content))
                .count();
            (mentions > 0).then(|| json!({ "session": name, "mentions": mentions }))
        })
        .collect()
}

/// Run `memnoth vault affected`.
pub fn run(
    ctx: &AppContext,
    name: &str,
    terms: &[String],
    limit: usize,
) -> Result<Outcome, ErrorOutcome> {
    let patterns: Vec<String> = std::iter::once(name)
        .chain(terms.iter().map(String::as_str))
        .map(|term| {
            pattern(term).ok_or_else(|| {
                ErrorOutcome::usage(format!("{term:?} has no letters or digits to search for"))
                    .with_fix("pass a word from the code with --term")
            })
        })
        .collect::<Result<_, _>>()?;
    let matcher = RegexBuilder::new(&patterns.join("|"))
        .case_insensitive(true)
        .multi_line(true)
        .build()
        .map_err(|error| ErrorOutcome::usage(format!("cannot search for that: {error}")))?;

    let history = super::history(ctx, name)?;
    let versions = history.data["versions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if versions.is_empty() {
        return Err(
            ErrorOutcome::not_found(format!("no belief named {name:?} was ever recorded"))
                .with_fix(format!("memnoth vault recall {name}")),
        );
    }
    let (outdated, current) = outdated_versions(&versions);

    let repository = git(
        &ctx.root,
        &["rev-parse".into(), "--is-shallow-repository".into()],
    );
    let history_note = match &repository {
        Err(_) => Some("this folder is not a git repository"),
        Ok(shallow) if shallow.trim() == "true" => {
            Some("this is a shallow clone; older commits are missing")
        }
        Ok(_) => None,
    };
    let store = SessionStore::new(&ctx.sessions_dir);
    let mut unreadable = 0usize;
    let sessions: Vec<(String, Session)> = if outdated.is_empty() {
        Vec::new()
    } else {
        store
            .list()
            .into_iter()
            .filter_map(|row| match Session::load_tolerant(Path::new(&row.path)) {
                Ok((session, _)) => Some((row.name, session)),
                Err(_) => {
                    unreadable += 1;
                    None
                }
            })
            .collect()
    };

    let mut text = format!("possibly affected by old beliefs about {name}\n");
    let mut rows = Vec::new();
    for version in &outdated {
        text.push_str(&format!(
            "\n  was      {}\n  from     {} → {}\n",
            version.summary,
            rfc3339(version.from),
            rfc3339(version.to)
        ));
        if let Some(reason) = &version.reason {
            text.push_str(&format!("  changed  {reason}\n"));
        }

        let found = match &repository {
            Err(_) => Value::Null,
            Ok(_) => Value::Array(commits(&ctx.root, &patterns, &matcher, version).map_err(
                |error| {
                    ErrorOutcome::new(ExitCode::Unexpected, "could not search the git history")
                        .with_cause(format!("{error:#}"))
                        .with_fix("run `git log` in this folder to see the problem")
                },
            )?),
        };
        match found.as_array() {
            None => text.push_str("  commits  not searched\n"),
            Some(commits) => {
                text.push_str(&format!("  commits  {}\n", commits.len()));
                for commit in commits.iter().take(limit) {
                    let places: Vec<&str> = commit["mentioned_in"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    text.push_str(&format!(
                        "    {}  {}  (in {})\n",
                        commit["commit"]
                            .as_str()
                            .unwrap_or("")
                            .get(..9)
                            .unwrap_or(""),
                        commit["subject"].as_str().unwrap_or(""),
                        places.join(", ")
                    ));
                }
                if commits.len() > limit {
                    text.push_str(&format!(
                        "    … {} more; raise --limit\n",
                        commits.len() - limit
                    ));
                }
            }
        }
        let talked = chats(&sessions, &matcher, version);
        text.push_str(&format!("  chats    {}\n", talked.len()));
        for chat in talked.iter().take(limit) {
            text.push_str(&format!(
                "    {}  ({} message(s))\n",
                chat["session"].as_str().unwrap_or(""),
                chat["mentions"]
            ));
        }
        rows.push(json!({
            "entity_id": version.entity_id,
            "summary": version.summary,
            "valid_from": version.from,
            "valid_to": version.to,
            "change_reason": version.reason,
            "commits": found,
            "chats": talked,
        }));
    }

    if outdated.is_empty() {
        text.push_str("  this belief has never changed, so nothing was built on an old version\n");
    } else {
        text.push_str(&format!(
            "\n  now      {}\n\nThese mention the belief while the old version was current. That does not prove\nthey relied on it; review them.\n",
            current.as_deref().unwrap_or("(no current belief)")
        ));
        if let Some(note) = history_note {
            text.push_str(&format!("note: {note}\n"));
        }
        if unreadable > 0 {
            text.push_str(&format!(
                "note: {unreadable} chat file(s) could not be read\n"
            ));
        }
    }

    Ok(Outcome::new(
        "vault.affected",
        text,
        json!({
            "name": name,
            "terms": terms,
            "current": current,
            "versions": rows,
            "git_note": history_note,
            "unreadable_chats": unreadable,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_term_matches_every_spelling_but_not_a_longer_word() {
        let matches = |term: &str, text: &str| {
            RegexBuilder::new(&pattern(term).unwrap())
                .case_insensitive(true)
                .build()
                .unwrap()
                .is_match(text)
        };
        for text in [
            "session_ttl = 15",
            "SESSION-TTL",
            "let sessionTtl;",
            "the session ttl",
        ] {
            assert!(matches("session-ttl", text), "{text}");
            assert!(matches("sessionTtl", text), "{text}");
        }
        assert!(matches("auth", "src/auth.rs"));
        assert!(!matches("auth", "the author"));
        assert!(!matches("auth", "oauth"));
        assert_eq!(pattern(" -- "), None);
    }

    #[test]
    fn only_versions_that_said_something_else_are_outdated() {
        let versions = [
            json!({ "entity_id": 1, "summary": "15 minutes", "valid_from": 10, "valid_to": 20 }),
            json!({ "entity_id": 1, "snapshot": { "summary": "15 minutes" }, "valid_from": 12,
                    "valid_to": 20, "change_reason": "PCI" }),
            json!({ "entity_id": 2, "summary": "", "valid_from": 20, "valid_to": 25 }),
            json!({ "entity_id": 3, "summary": "30 minutes", "valid_from": 25, "valid_to": 30 }),
            json!({ "entity_id": 4, "summary": "30 minutes", "valid_from": 30, "valid_to": null }),
        ];
        let (outdated, current) = outdated_versions(&versions);
        assert_eq!(current.as_deref(), Some("30 minutes"));
        assert_eq!(
            outdated,
            [Outdated {
                entity_id: 1,
                summary: "15 minutes".into(),
                from: 10,
                to: 20,
                reason: Some("PCI".into()),
            }]
        );
    }
}
