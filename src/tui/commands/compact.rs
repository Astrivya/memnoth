//! `/compact [focus]` — summarise the transcript through the configured model.
//!
//! Compaction is destructive to a conversation, so it never touches the
//! original: the live session is checkpointed first
//! ([`CheckpointStore`]), the model writes a summary, and the result is saved as
//! `<session>-compact.jsonl`. The original stays exactly as it was.

use anyhow::{Result, bail};
use serde_json::json;

use crate::checkpoint::{CheckpointStore, latest_session};
use crate::context::AppContext;
use crate::output::{ErrorOutcome, Outcome};
use crate::provider;
use memnoth_session::{Role, Session};

/// Messages kept verbatim after the summary. The last exchange is what a
/// follow-up question refers to, so dropping it makes the compaction useless.
pub(crate) const KEEP_TAIL: usize = 2;

/// Compaction summarises the transcript it already has in the prompt, so the
/// turn is offered no tools at all.
const ALLOWED_TOOLS: &[String] = &[];

/// `/compact [focus]` — compact the newest conversation.
pub fn run(ctx: &AppContext, focus: Option<&str>) -> Result<Outcome, ErrorOutcome> {
    compact(ctx, focus).map_err(|error| ErrorOutcome::from_anyhow(&error))
}

/// What a live-session `/compact` produced: the summary, the replacement
/// history, token totals and the checkpoint/loss record the UI files.
#[derive(Debug, Clone)]
pub(crate) struct TuiCompaction {
    pub summary: String,
    pub messages: Vec<memnoth_session::Message>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub input_estimated: bool,
    pub output_estimated: bool,
    pub context_after: u64,
    pub before_messages: usize,
    pub kept_messages: usize,
    pub loss: Option<crate::compaction_loss::CompactionLossRecord>,
    pub checkpoint_seq: usize,
    pub checkpoint_name: String,
    pub checkpoint_snapshot: String,
    pub elapsed_ms: i64,
}

/// Summarise the live in-memory session for the TUI card. The session is
/// checkpointed first, exactly like the CLI verb; the original file is
/// replaced only by the caller after the summary lands, so a failed or
/// cancelled summary leaves the conversation untouched.
pub(crate) fn compact_live(
    ctx: &AppContext,
    source: &Session,
    focus: Option<&str>,
) -> Result<TuiCompaction> {
    if source.messages.is_empty() {
        bail!("nothing to compact yet — ask something first");
    }
    let settings = provider::Settings::load(&ctx.config)?;
    if !settings.ready() {
        bail!(
            "no model configured ({}) — compaction needs a summariser; /models connects a provider",
            settings.key_hint()
        );
    }
    let session_name = source.id.clone();
    let checkpoint = CheckpointStore::new(&ctx.home).create(
        &ctx.sessions_dir,
        &session_name,
        "before compact",
        Some(&ctx.root),
    )?;
    let prompt = summary_prompt(source, focus);
    let mut tools = provider::Toolbox::new(ctx);
    let mut silent = |_line: &str| {};
    let answer = provider::run_turn_scoped(
        &settings,
        &ctx.root,
        &[],
        &prompt,
        &mut tools,
        &mut silent,
        "",
        &mut |_| {},
        ALLOWED_TOOLS,
    )?;
    let compacted = build_compacted(source, &answer.text, KEEP_TAIL);
    let loss = crate::compaction_loss::record_from_manual(
        &session_name,
        "tui",
        &source.messages,
        &answer.text,
        KEEP_TAIL,
        focus,
        u64::try_from(memnoth_session::now_ms()).unwrap_or(0),
        false,
    );
    let chars: usize = compacted
        .messages
        .iter()
        .map(|message| message.content.chars().count())
        .sum();
    let context_after = (chars.div_ceil(4)).max(1) as u64;
    let input_estimated = !answer.input_usage_reported || answer.input_tokens == 0;
    let output_estimated = !answer.output_usage_reported || answer.output_tokens == 0;
    let input_tokens = if input_estimated {
        (prompt.chars().count().div_ceil(4)).max(1) as u64
    } else {
        answer.input_tokens
    };
    let output_tokens = if output_estimated {
        (answer.text.chars().count().div_ceil(4)).max(1) as u64
    } else {
        answer.output_tokens
    };
    let kept_messages = compacted.messages.len().saturating_sub(1);
    Ok(TuiCompaction {
        summary: answer.text.trim().to_string(),
        messages: compacted.messages,
        input_tokens,
        output_tokens,
        input_estimated,
        output_estimated,
        context_after,
        before_messages: source.messages.len(),
        kept_messages,
        loss,
        checkpoint_seq: checkpoint.seq,
        checkpoint_name: checkpoint.name,
        checkpoint_snapshot: checkpoint.snapshot,
        elapsed_ms: 0,
    })
}

fn compact(ctx: &AppContext, focus: Option<&str>) -> Result<Outcome> {
    let session_name = latest_session(&ctx.sessions_dir)?;
    let source = ctx.sessions_dir.join(format!("{session_name}.jsonl"));
    let session = Session::load(&source)?;
    if session.messages.is_empty() {
        bail!("{session_name} has no messages to compact");
    }

    let settings = provider::Settings::load(&ctx.config)?;
    if !settings.ready() {
        bail!(
            "no model configured ({}) — compaction needs a summariser; /models connects a provider",
            settings.key_hint()
        );
    }

    // Checkpoint first. A summary that loses the thread must not be the only
    // copy of the conversation.
    let checkpoint = CheckpointStore::new(&ctx.home).create(
        &ctx.sessions_dir,
        &session_name,
        "before compact",
        Some(&ctx.root),
    )?;

    let prompt = summary_prompt(&session, focus);
    let mut tools = provider::Toolbox::new(ctx);
    let mut silent = |_line: &str| {};
    let answer = provider::run_turn_scoped(
        &settings,
        &ctx.root,
        &[],
        &prompt,
        &mut tools,
        &mut silent,
        "",
        &mut |_| {},
        ALLOWED_TOOLS,
    )?;

    let mut compacted = build_compacted(&session, &answer.text, KEEP_TAIL);

    // Record what the summary replaced: pre-tail messages folded into the
    // summary, the tail kept verbatim. The record is stamped onto the
    // compacted session's loss chain and saved with it, so the compacted
    // file carries its own loss record; the original session is unchanged
    // and keeps whatever chain it already had.
    let loss = crate::compaction_loss::record_from_manual(
        &session_name,
        "cli",
        &session.messages,
        &answer.text,
        KEEP_TAIL,
        focus,
        u64::try_from(memnoth_session::now_ms()).unwrap_or(0),
        false,
    );
    let loss = match loss {
        Some(record) => {
            crate::compaction_loss::append_records_to_session(&mut compacted, &[record])?
                .into_iter()
                .next()
        }
        None => None,
    };
    let path = compacted.save(&ctx.sessions_dir)?;
    let loss_line = loss.as_ref().map_or_else(
        String::new,
        |record| {
            format!(
                "\n  loss: {} summarised, {} tail-kept, {} dropped; retention not checked on this path yet",
                record.counts.summarised, record.counts.tail_kept, record.counts.dropped,
            )
        },
    );

    let kept = compacted.messages.len().saturating_sub(1);
    let text = format!(
        "compacted {session_name}: {} messages → 1 summary + {kept} kept\n  checkpoint {} \"{}\": {}\n  compacted file: {}\n  resume with: mn --resume {session_name}-compact\n  {session_name} itself is unchanged{loss_line}",
        session.messages.len(),
        checkpoint.seq,
        checkpoint.name,
        checkpoint.snapshot,
        path.display(),
    );

    Ok(Outcome::new(
        "compact",
        text,
        json!({
            "verb": "compact",
            "available": true,
            "session": session_name,
            "original_messages": session.messages.len(),
            "kept_messages": kept,
            "summary_bytes": answer.text.len(),
            "checkpoint": checkpoint.snapshot,
            "checkpoint_seq": checkpoint.seq,
            "compaction_loss": loss,
            "path": path.display().to_string(),
            "resume": format!("mn --resume {session_name}-compact"),
        }),
    ))
}

/// The prompt a summariser is asked for.
///
/// It names what must survive: a summary that drops a file path or an error is
/// worse than no compaction, because the next turn will act on it.
pub(crate) fn summary_prompt(session: &Session, focus: Option<&str>) -> String {
    let mut prompt = String::new();
    prompt.push_str(
        "Summarise this coding session for a continuation. Preserve, verbatim: file paths, \
         commands run, errors seen, decisions made, and anything still unresolved. Do not call \
         tools or ask questions; if anything is unclear, state your assumption or note the gap. \
         Answer with the summary only.\n",
    );
    if let Some(focus) = focus.map(str::trim).filter(|focus| !focus.is_empty()) {
        prompt.push_str(&format!("Focus on: {focus}\n"));
    }
    prompt.push_str(&format!(
        "\n{} messages follow.\n\n",
        session.messages.len()
    ));
    const MAX_SUMMARY_INPUT_CHARS: usize = 120_000;
    let mut lines: Vec<String> = Vec::with_capacity(session.messages.len());
    for message in &session.messages {
        let role = match message.role {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::System => "system",
            Role::Tool => "tool",
        };
        let mut line = format!("{role}: {}\n\n", message.content);
        if line.chars().count() > MAX_SUMMARY_INPUT_CHARS {
            line = line.chars().take(MAX_SUMMARY_INPUT_CHARS).collect();
            line.push_str("\n[message truncated to stay within the summariser budget]\n\n");
        }
        lines.push(line);
    }
    let mut used = 0usize;
    let mut first_kept = lines.len();
    for (index, line) in lines.iter().enumerate().rev() {
        let len = line.chars().count();
        if used + len > MAX_SUMMARY_INPUT_CHARS {
            break;
        }
        used += len;
        first_kept = index;
    }
    if first_kept > 0 {
        prompt.push_str(&format!(
            "[{first_kept} older message(s) omitted to stay within the summariser budget]\n\n"
        ));
    }
    for line in &lines[first_kept..] {
        prompt.push_str(line);
    }
    prompt
}

/// The compacted conversation: one summary message, then the last `keep`
/// messages verbatim.
pub(crate) fn build_compacted(original: &Session, summary: &str, keep: usize) -> Session {
    let mut compacted = Session::new(&original.model);
    compacted.id = format!("{}-compact", original.id);
    compacted.created_ms = crate::session::now_ms();
    compacted.push(
        Role::System,
        format!(
            "Compacted summary of {} messages:\n\n{}",
            original.messages.len(),
            summary.trim()
        ),
    );
    let tail = original.messages.len().saturating_sub(keep);
    for message in &original.messages[tail..] {
        compacted.messages.push(message.clone());
    }
    compacted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        let mut session = Session::new("memnoth-local");
        session.id = "payments".to_string();
        session.push(Role::User, "fix the redirect");
        session.push(Role::Assistant, "edited src/login.rs");
        session.push(Role::User, "now add a test");
        session.push(Role::Assistant, "added tests/login.rs");
        session
    }

    #[test]
    fn the_prompt_carries_every_message_and_the_focus() {
        let prompt = summary_prompt(&session(), Some("the redirect"));
        assert!(prompt.contains("user: fix the redirect"));
        assert!(prompt.contains("assistant: added tests/login.rs"));
        assert!(prompt.contains("Focus on: the redirect"));
        assert!(prompt.contains("4 messages follow"));
        assert!(prompt.contains("Do not call tools or ask questions"));
        assert!(prompt.contains("state your assumption or note the gap"));
    }

    #[test]
    fn compact_offers_no_tools_at_all() {
        assert!(
            ALLOWED_TOOLS.is_empty(),
            "compaction answers from the transcript alone"
        );
    }

    #[test]
    fn the_compacted_session_is_a_summary_plus_the_tail() {
        let compacted = build_compacted(&session(), "  the redirect was fixed  ", KEEP_TAIL);
        assert_eq!(compacted.id, "payments-compact");
        assert_eq!(compacted.messages.len(), 3, "summary + two kept");
        assert_eq!(compacted.messages[0].role, Role::System);
        assert!(
            compacted.messages[0]
                .content
                .contains("the redirect was fixed")
        );
        assert!(compacted.messages[0].content.contains("4 messages"));
        assert_eq!(compacted.messages[1].content, "now add a test");
        assert_eq!(compacted.messages[2].content, "added tests/login.rs");
    }

    #[test]
    fn a_short_session_keeps_everything() {
        let mut short = Session::new("memnoth-local");
        short.id = "one".to_string();
        short.push(Role::User, "hello");
        let compacted = build_compacted(&short, "said hello", KEEP_TAIL);
        assert_eq!(compacted.messages.len(), 2);
        assert_eq!(compacted.messages[1].content, "hello");
    }
}
