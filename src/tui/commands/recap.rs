//! `/recap` - what this session actually did, from its own record.
//!
//! The recap is a provider turn over the session's own messages, returned to the
//! screen and never written back. With no model configured it refuses rather
//! than inventing a sentence, and it reports the real turn count it summarised.

use anyhow::{Context, Result, bail};
use serde_json::json;

use crate::checkpoint::latest_session;
use crate::context::AppContext;
use crate::output::{ErrorOutcome, Outcome};
use crate::provider::{self, CancelToken};
use memnoth_session::{Role, Session};

/// `/recap` summarises the transcript it already has in the prompt, so the
/// turn is offered no tools at all.
const ALLOWED_TOOLS: &[String] = &[];

/// `/recap` - one-paragraph summary of this session.
pub fn run(ctx: &AppContext) -> Result<Outcome, ErrorOutcome> {
    recap(ctx).map_err(|error| ErrorOutcome::from_anyhow(&error))
}

fn recap(ctx: &AppContext) -> Result<Outcome> {
    let session_name = latest_session(&ctx.sessions_dir)?;
    let path = ctx.sessions_dir.join(format!("{session_name}.jsonl"));
    let session =
        Session::load(&path).with_context(|| format!("cannot read session {}", path.display()))?;
    if session.messages.is_empty() {
        bail!("{session_name} has no messages to recap");
    }
    recap_session(ctx, &session, &session_name, None)
}

/// Summarise the live in-memory session on a worker thread. The optional
/// cancellation token stops the provider request/stream when Esc cancels the
/// verb; nothing is written back in either case.
pub(crate) fn recap_live(
    ctx: &AppContext,
    session: &Session,
    cancel: Option<CancelToken>,
) -> Result<Outcome> {
    if session.messages.is_empty() {
        bail!("nothing to recap yet - ask something first");
    }
    recap_session(ctx, session, &session.id, cancel)
}

fn recap_session(
    ctx: &AppContext,
    session: &Session,
    session_name: &str,
    cancel: Option<CancelToken>,
) -> Result<Outcome> {
    let settings = provider::Settings::load(&ctx.config)?;
    if !settings.ready() {
        bail!(
            "no model configured ({}) - /recap needs one; /models connects a provider",
            settings.key_hint()
        );
    }

    let mut tools = provider::Toolbox::new(ctx);
    let mut silent = |_line: &str| {};
    let answer = provider::run_turn_scoped_with_cancel(
        &settings,
        &ctx.root,
        &[],
        &recap_prompt(session),
        &mut tools,
        &mut silent,
        "",
        &mut |_| {},
        ALLOWED_TOOLS,
        cancel,
    )?;

    Ok(Outcome::new(
        "recap",
        format!(
            "recap of {session_name} ({} messages):\n{}",
            session.messages.len(),
            answer.text.trim()
        ),
        json!({
            "verb": "recap",
            "available": true,
            "session": session_name,
            "messages": session.messages.len(),
            "summary": answer.text,
        }),
    ))
}

/// The recap prompt: the transcript, with an explicit length limit.
pub(crate) fn recap_prompt(session: &Session) -> String {
    let mut prompt = String::from(
        "Summarise this coding session in one short paragraph: what was asked, what changed, and \
         what is still open. Do not call tools or ask questions; if anything is unclear, state \
         your assumption or note the gap instead of asking. Answer with the paragraph only.\n\n",
    );
    const MAX_RECAP_INPUT_CHARS: usize = 60_000;
    let mut lines: Vec<String> = Vec::with_capacity(session.messages.len());
    for message in &session.messages {
        let role = match message.role {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::System => "system",
            Role::Tool => "tool",
        };
        let mut line = format!("{role}: {}\n\n", message.content);
        if line.chars().count() > MAX_RECAP_INPUT_CHARS {
            line = line.chars().take(MAX_RECAP_INPUT_CHARS).collect();
            line.push_str("\n[message truncated]\n\n");
        }
        lines.push(line);
    }
    let mut used = 0usize;
    let mut first_kept = lines.len();
    for (index, line) in lines.iter().enumerate().rev() {
        let len = line.chars().count();
        if used + len > MAX_RECAP_INPUT_CHARS {
            break;
        }
        used += len;
        first_kept = index;
    }
    if first_kept > 0 {
        prompt.push_str(&format!(
            "[{first_kept} older message(s) omitted to stay within the recap budget]\n\n"
        ));
    }
    for line in &lines[first_kept..] {
        prompt.push_str(line);
    }
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_carries_the_transcript_and_asks_for_one_paragraph() {
        let mut session = Session::new("memnoth-local");
        session.push(Role::User, "fix the redirect");
        session.push(Role::Assistant, "edited src/login.rs");
        let prompt = recap_prompt(&session);
        assert!(prompt.contains("one short paragraph"));
        assert!(prompt.contains("Do not call tools or ask questions"));
        assert!(prompt.contains("state your assumption or note the gap"));
        assert!(prompt.contains("user: fix the redirect"));
        assert!(prompt.contains("assistant: edited src/login.rs"));
    }

    #[test]
    fn recap_offers_no_tools_at_all() {
        assert!(
            ALLOWED_TOOLS.is_empty(),
            "recap answers from the transcript alone"
        );
    }
}
