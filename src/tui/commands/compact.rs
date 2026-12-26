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
use crate::provider::{self, CancelToken};
use memnoth_session::{Role, Session};

/// Messages kept verbatim after the summary. The last exchange is what a
/// follow-up question refers to, so dropping it makes the compaction useless.
pub(crate) const KEEP_TAIL: usize = 2;

/// Compaction summarises the transcript it already has in the prompt, so the
/// turn is offered no tools at all.
const ALLOWED_TOOLS: &[String] = &[];

/// Soft per-map-chunk character budget for large transcripts. A session that
/// fits in one chunk keeps the single-shot prompt; beyond it, chunks are
/// summarised independently and reduced, so no old message is silently omitted.
const MAP_CHUNK_CHARS: usize = 40_000;
/// One oversized message is clipped at this budget before entering a chunk.
const MAX_MESSAGE_CHARS: usize = 80_000;
/// Bound on the reduce prompt; each partial summary gets a fair share.
const MAX_REDUCE_CHARS: usize = 120_000;

/// The summariser's answer plus enough accounting to price a map-reduce run.
#[derive(Debug, Clone)]
struct SummaryAnswer {
    text: String,
    input_tokens: u64,
    output_tokens: u64,
    input_reported: bool,
    output_reported: bool,
    prompt_chars: usize,
    output_chars: usize,
}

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
    cancel: Option<CancelToken>,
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
    let answer = summarize_session(ctx, &settings, source, focus, cancel.as_ref())?;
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
    let input_estimated = !answer.input_reported || answer.input_tokens == 0;
    let output_estimated = !answer.output_reported || answer.output_tokens == 0;
    let input_tokens = if input_estimated {
        (answer.prompt_chars.div_ceil(4)).max(1) as u64
    } else {
        answer.input_tokens
    };
    let output_tokens = if output_estimated {
        (answer.output_chars.div_ceil(4)).max(1) as u64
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

    let answer = summarize_session(ctx, &settings, &session, focus, None)?;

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

/// Run the map-reduce summary pipeline for one session.
///
/// A transcript that fits one prompt keeps the single-shot path. Larger
/// transcripts are split into bounded chunks, each summarised independently,
/// then the partial summaries are reduced into the final continuation summary.
/// That keeps old paths/commands/errors in the result instead of dropping the
/// oldest messages at the prompt budget.
fn summarize_session(
    ctx: &AppContext,
    settings: &provider::Settings,
    source: &Session,
    focus: Option<&str>,
    cancel: Option<&CancelToken>,
) -> Result<SummaryAnswer> {
    let prompts = summary_prompts(source, focus);
    if prompts.len() <= 1 {
        let Some(prompt) = prompts.first() else {
            bail!("nothing to summarise");
        };
        return run_summary_turn(ctx, settings, prompt, cancel);
    }
    let total = prompts.len();
    let mut input_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut input_reported = true;
    let mut output_reported = true;
    let mut prompt_chars = 0usize;
    let mut output_chars = 0usize;
    let mut parts = Vec::with_capacity(total);
    for (index, prompt) in prompts.iter().enumerate() {
        check_summary_cancelled(cancel)?;
        let answer = run_summary_turn(ctx, settings, prompt, cancel)?;
        input_tokens = input_tokens.saturating_add(answer.input_tokens);
        output_tokens = output_tokens.saturating_add(answer.output_tokens);
        input_reported &= answer.input_reported;
        output_reported &= answer.output_reported;
        prompt_chars = prompt_chars.saturating_add(answer.prompt_chars);
        output_chars = output_chars.saturating_add(answer.output_chars);
        parts.push(format!(
            "Part {}/{}:\n{}",
            index + 1,
            total,
            answer.text.trim()
        ));
    }
    check_summary_cancelled(cancel)?;
    let reduce = reduce_prompt(&parts, focus, source.messages.len());
    let answer = run_summary_turn(ctx, settings, &reduce, cancel)?;
    input_tokens = input_tokens.saturating_add(answer.input_tokens);
    output_tokens = output_tokens.saturating_add(answer.output_tokens);
    input_reported &= answer.input_reported;
    output_reported &= answer.output_reported;
    prompt_chars = prompt_chars.saturating_add(answer.prompt_chars);
    output_chars = output_chars.saturating_add(answer.output_chars);
    Ok(SummaryAnswer {
        text: answer.text,
        input_tokens,
        output_tokens,
        input_reported,
        output_reported,
        prompt_chars,
        output_chars,
    })
}

fn check_summary_cancelled(cancel: Option<&CancelToken>) -> Result<()> {
    if cancel.is_some_and(CancelToken::is_cancelled) {
        bail!("cancelled; the original session is unchanged");
    }
    Ok(())
}

fn run_summary_turn(
    ctx: &AppContext,
    settings: &provider::Settings,
    prompt: &str,
    cancel: Option<&CancelToken>,
) -> Result<SummaryAnswer> {
    check_summary_cancelled(cancel)?;
    let mut tools = provider::Toolbox::new(ctx);
    let mut silent = |_line: &str| {};
    let answer = provider::run_turn_scoped_with_cancel(
        settings,
        &ctx.root,
        &[],
        prompt,
        &mut tools,
        &mut silent,
        "",
        &mut |_| {},
        ALLOWED_TOOLS,
        cancel.cloned(),
    )?;
    Ok(SummaryAnswer {
        input_tokens: answer.input_tokens,
        output_tokens: answer.output_tokens,
        input_reported: answer.input_usage_reported,
        output_reported: answer.output_usage_reported,
        prompt_chars: prompt.chars().count(),
        output_chars: answer.text.chars().count(),
        text: answer.text,
    })
}

/// One prompt per map chunk, or the original single prompt when the whole
/// transcript fits.
fn summary_prompts(session: &Session, focus: Option<&str>) -> Vec<String> {
    let mut chunks: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut used = 0usize;
    for message in &session.messages {
        let role = match message.role {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::System => "system",
            Role::Tool => "tool",
        };
        let mut line = format!("{role}: {}\n\n", message.content);
        if line.chars().count() > MAX_MESSAGE_CHARS {
            line = line.chars().take(MAX_MESSAGE_CHARS).collect();
            line.push_str("\n[message truncated to stay within the summariser chunk budget]\n\n");
        }
        let len = line.chars().count();
        if !current.is_empty() && used.saturating_add(len) > MAP_CHUNK_CHARS {
            chunks.push(std::mem::take(&mut current));
            used = 0;
        }
        used = used.saturating_add(len);
        current.push(line);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    if chunks.len() <= 1 {
        return vec![summary_prompt(session, focus)];
    }
    let total = chunks.len();
    chunks
        .into_iter()
        .enumerate()
        .map(|(index, lines)| chunk_prompt(index + 1, total, &lines, focus))
        .collect()
}

fn chunk_prompt(index: usize, total: usize, lines: &[String], focus: Option<&str>) -> String {
    let mut prompt = String::new();
    prompt.push_str(&format!(
        "Summarise part {index} of {total} of a coding session for a later merge. Preserve, \
         verbatim: file paths, commands run, errors seen, decisions made, and anything still \
         unresolved. Do not call tools or ask questions; if anything is unclear, state your \
         assumption or note the gap. Answer with the summary only.\n"
    ));
    if let Some(focus) = focus.map(str::trim).filter(|focus| !focus.is_empty()) {
        prompt.push_str(&format!("Focus on: {focus}\n"));
    }
    prompt.push_str(&format!(
        "\n{} message(s) follow in this part.\n\n",
        lines.len()
    ));
    for line in lines {
        prompt.push_str(line);
    }
    prompt
}

/// Reduce partial summaries into one continuation summary, sharing the input
/// budget across parts so no part is silently dropped.
fn reduce_prompt(parts: &[String], focus: Option<&str>, message_count: usize) -> String {
    let mut prompt = String::new();
    prompt.push_str(
        "Combine these partial summaries of one coding session into a single continuation \
         summary. Preserve verbatim: file paths, commands run, errors seen, decisions made, and \
         anything still unresolved. Reconcile duplicates instead of repeating them. Do not call \
         tools or ask questions. Answer with the summary only.\n",
    );
    if let Some(focus) = focus.map(str::trim).filter(|focus| !focus.is_empty()) {
        prompt.push_str(&format!("Focus on: {focus}\n"));
    }
    prompt.push_str(&format!(
        "\n{message_count} original messages are covered by {} partial summaries.\n\n",
        parts.len()
    ));
    let per_part = MAX_REDUCE_CHARS / parts.len().max(1);
    for (index, part) in parts.iter().enumerate() {
        let mut text = part.as_str();
        let clipped;
        if text.chars().count() > per_part {
            clipped = format!(
                "{}\n[part truncated to fit the reduce budget]",
                text.chars().take(per_part).collect::<String>()
            );
            text = &clipped;
        }
        prompt.push_str(&format!(
            "--- summary {} ---\n{}\n\n",
            index + 1,
            text.trim()
        ));
    }
    prompt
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
    fn large_sessions_split_into_bounded_map_chunks_and_reduce() {
        let mut large = Session::new("memnoth-local");
        large.id = "large".to_string();
        for index in 0..40 {
            large.push(Role::User, format!("user-{index} {}", "x".repeat(2_000)));
            large.push(
                Role::Assistant,
                format!("assistant-{index} edited src/file_{index}.rs"),
            );
        }
        let prompts = summary_prompts(&large, Some("the redirect"));
        assert!(
            prompts.len() > 1,
            "large session must map over several chunks"
        );
        let joined = prompts.join("\n");
        assert!(joined.contains("user-0 "), "oldest message must survive");
        assert!(joined.contains("assistant-39 edited src/file_39.rs"));
        let parts: Vec<String> = (0..prompts.len())
            .map(|index| format!("Part {}: summary {}", index + 1, index))
            .collect();
        let reduce = reduce_prompt(&parts, Some("the redirect"), large.messages.len());
        assert!(reduce.contains("Focus on: the redirect"));
        assert!(reduce.contains("40 original messages") || reduce.contains("80 original messages"));
        assert!(reduce.contains("summary 1"));
    }

    #[test]
    fn a_short_session_keeps_the_single_shot_prompt() {
        let prompts = summary_prompts(&session(), None);
        assert_eq!(prompts.len(), 1);
        assert!(prompts[0].contains("4 messages follow"));
    }

    #[test]
    fn a_cancelled_summary_stops_before_any_request() {
        let token = CancelToken::new();
        token.cancel();
        let error = check_summary_cancelled(Some(&token)).unwrap_err();
        assert!(error.to_string().contains("cancelled"), "{error}");
        assert!(check_summary_cancelled(None).is_ok());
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
