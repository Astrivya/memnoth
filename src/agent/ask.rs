//! `mn ask` — one question, one answer, no screen.
//!
//! The session is the product's face, but a pipe cannot use a face. This verb
//! is the same turn without the TUI: it resolves one prompt from the command
//! line or stdin, runs the provider with a read-only toolbox and the same
//! system prompt, and renders the answer as text, one JSON envelope, or one
//! event per line.
//!
//! Two rules are deliberate:
//!
//! * **No prompt, no hang.** With no argument and a terminal on stdin, the verb
//!   refuses and names the three forms. It only reads stdin when it is a pipe,
//!   so a script with a closed stdin gets a typed usage error rather than a wait.
//! * **No approver, no tool writes.** Only the read-only tools are offered
//!   (`READ_ONLY_TOOLS`) and the toolbox refuses every write when nobody can
//!   approve it, so an unattended `ask` can read the vault and the graph but
//!   cannot edit a file from a tool call — and there is no `ask_user` to ask
//!   with, so the prompt tells the model to state its assumptions. After the
//!   answer resolves, `ask` records it in the vault as a decision belief
//!   (unless `--no-store` is passed) so the answer stays reusable.

use std::io::{IsTerminal, Read};

use anyhow::Result;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::cli::AskArgs;
use crate::context::AppContext;
use crate::output::{ErrorOutcome, ExitCode, Outcome};
use crate::provider;

/// The three rendering shapes are distinct products, not formatting flags:
/// text for a person, one envelope for a parser, and a stream for a reader that
/// wants to see a tool round before the answer arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Text,
    Json,
    Jsonl,
}

/// The only tools a headless `ask` turn may call: reads over the vault, the
/// code graph and the workspace files. Write tools, `ask_user`, `delegate`,
/// `run_command` and every `mcp_*` / `web_*` tool are excluded — there is
/// nobody on this surface to approve a write or answer a question.
const READ_ONLY_TOOLS: &[&str] = &[
    "vault_recall",
    "vault_history",
    "vault_asof",
    "vault_contradictions",
    "kg_search",
    "kg_explore",
    "kg_impact",
    "kg_callers",
    "kg_callees",
    "kg_def",
    "kg_refs",
    "kg_status",
    "read_file",
    "get_diagnostics",
    "search_text",
];

fn read_only_tools() -> Vec<String> {
    READ_ONLY_TOOLS
        .iter()
        .map(|name| (*name).to_string())
        .collect()
}

/// The prompt as the model sees it: the caller's words, with the headless
/// rule in front of them. With no `ask_user` on the wire and nobody reading
/// a follow-up question out of a pipe, ambiguity is answered by stating the
/// assumption made, never by asking.
fn turn_prompt(prompt: &str) -> String {
    format!(
        "This is a headless `mn ask` turn with nobody to ask: do not ask the user a question \
         and do not request approval. If the request is ambiguous or blocked, state the \
         assumption you are making and answer on that basis.\n\n{prompt}"
    )
}

/// The tools a prompt sent over `mn serve` may use: [`READ_ONLY_TOOLS`]
/// without the ones that return raw workspace files. The answer can cross a
/// Wi-Fi network as plain HTTP, and `read_file` would hand over a project's
/// `.env` as readily as its README.
fn served_tools() -> Vec<String> {
    READ_ONLY_TOOLS
        .iter()
        .filter(|name| !matches!(**name, "read_file" | "search_text"))
        .map(|name| (*name).to_string())
        .collect()
}

/// One prompt sent over `mn serve`, answered with [`served_tools`]. Returns
/// the answer and the model that gave it.
pub(crate) fn answer_served(
    ctx: &AppContext,
    history: &[provider::Exchange],
    prompt: &str,
) -> Result<(provider::Answer, String), ErrorOutcome> {
    let settings = provider::Settings::load(&ctx.config)
        .map_err(|error| ErrorOutcome::usage(format!("model config: {error:#}")))?;
    if !settings.ready() {
        return Err(ErrorOutcome::auth(
            "no model configured on the laptop; run `mn connect add` there",
        ));
    }
    let mut tools = provider::Toolbox::new(ctx);
    let answer = provider::run_turn_scoped(
        &settings,
        &ctx.root,
        history,
        &turn_prompt(prompt),
        &mut tools,
        &mut |_| {},
        "",
        &mut |_| {},
        &served_tools(),
    )
    .map_err(|error| provider_failure(&error, "mn serve"))?;
    Ok((answer, settings.model))
}

/// Fold a gate reason into one printable line: trim the edges, map every
/// embedded `\n` or `\r` to a single space, and return the literal `none` when
/// nothing is left. Unicode and ordinary spaces are carried through untouched;
/// each line-break character becomes exactly one space.
pub fn normalize_reason(reason: &str) -> String {
    let reason = reason.trim();
    if reason.is_empty() {
        return "none".to_string();
    }
    reason
        .chars()
        .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
        .collect()
}

/// Render the headless gate decision as one line: `allow` or `deny`, then a
/// literal ` reason=` and either the caller's reason or `none` when it is blank.
/// A reason that slips in a line break is folded to a space so the result stays
/// a single line.
pub fn render_ask_gate_text(allowed: bool, reason: &str) -> String {
    let verdict = if allowed { "allow" } else { "deny" };
    format!("{verdict} reason={}", normalize_reason(reason))
}

pub fn run(ctx: &AppContext, args: &AskArgs) -> Result<Outcome, ErrorOutcome> {
    let format = format_of(ctx, args)?;
    let prompt = read_prompt(args)?;
    let original_prompt = prompt.clone();

    let settings = provider::Settings::load(&ctx.config).map_err(|error| {
        ErrorOutcome::usage(format!("model config: {error:#}"))
            .with_fix("run `mn doctor` to see the provider settings")
    })?;
    if !settings.ready() {
        return Err(ErrorOutcome::auth("no model configured").with_fix(format!(
            "export {} or run `mn connect add`",
            settings.key_hint()
        )));
    }

    let streaming = format == Format::Jsonl;
    let mut tools = provider::Toolbox::new(ctx);
    let mut on_note = |line: &str| {
        if streaming {
            println!("{}", json!({ "type": "note", "text": line }));
        } else {
            // A session screen hands out a channel; printing here would write
            // through its frame.
            ctx.progress(format!("· {line}"));
        }
    };

    let prompt = turn_prompt(&prompt);
    let allowed = read_only_tools();
    let answer = provider::run_turn_scoped(
        &settings,
        &ctx.root,
        &[],
        &prompt,
        &mut tools,
        &mut on_note,
        "",
        &mut |_| {},
        &allowed,
    )
    .map_err(|error| {
        let outcome = failure(&error);
        if streaming {
            let mut event = json!({
                "type": "error",
                "ok": false,
                "code": outcome.code,
                "message": outcome.message,
                "cause": outcome.cause,
                "fix": outcome.fix,
                "docs": outcome.docs_url,
            });
            if let Some(object) = event.as_object_mut() {
                object.retain(|_, value| !value.is_null());
            }
            println!("{event}");
        }
        outcome
    })?;

    let stored = if args.no_store {
        None
    } else {
        store_answer(ctx, &original_prompt, &answer.text)
    };
    let data = json!({
        "text": answer.text,
        "model": settings.model,
        "provider": settings.kind.name(),
        "usage": {
            "input_tokens": answer.input_tokens,
            "output_tokens": answer.output_tokens,
        },
        "rounds": answer.rounds,
        "truncated": answer.truncated,
        "stored": stored,
    });

    let text = match format {
        Format::Text => answer.text,
        Format::Json => {
            serde_json::to_string_pretty(&crate::output::success_envelope("ask", &data))
                .unwrap_or_else(|_| "{\"ok\":false,\"error\":\"unserializable answer\"}".into())
        }
        Format::Jsonl => {
            let mut event = data.clone();
            event["type"] = json!("answer");
            event["ok"] = json!(true);
            event.to_string()
        }
    };

    Ok(Outcome::new("ask", text, data))
}

/// Persist the resolved answer as a decision belief, best-effort. The question
/// names the entity and the answer is its first decision fact, with provenance
/// carrying the original question as the reason.
/// True when a model reply says only that it found nothing. Such a reply is
/// not a decision and must not enter the vault.
fn answer_is_empty_reply(content: &str) -> bool {
    let lower = content.trim().to_lowercase();
    let lower = lower.trim_matches(|c: char| !c.is_alphanumeric());
    const PREFIXES: &[&str] = &[
        "i could not find",
        "i couldn't find",
        "i cannot find",
        "i can't find",
        "could not find",
        "couldn't find",
        "nothing was found",
        "no information was found",
        "there is no information",
        "there's no information",
        "i don't know",
        "i do not know",
        "i cannot answer",
        "i can't answer",
        "unable to find",
        "not enough information",
    ];
    PREFIXES.iter().any(|prefix| lower.starts_with(prefix))
}

fn store_answer(ctx: &AppContext, prompt: &str, answer: &str) -> Option<serde_json::Value> {
    let content = answer.trim();
    if content.is_empty() || answer_is_empty_reply(content) {
        return None;
    }
    let engine = ctx.open_vault().ok()?;
    let now = memnoth_engine::now_ms();
    let trimmed_prompt = prompt.trim();
    let first_line = trimmed_prompt.lines().next().unwrap_or("mn ask").trim();
    let base: String = if first_line.is_empty() {
        "mn ask".to_string()
    } else {
        first_line.chars().take(120).collect()
    };
    // Two questions that share a first line (for example `Explain this:` with
    // different code) must not share one entry, so a multi-line or truncated
    // prompt carries a short digest of the complete question in its name.
    let name = if trimmed_prompt == base {
        base
    } else {
        let digest = Sha256::digest(trimmed_prompt.as_bytes());
        format!("{base} #{}", hex_prefix(&digest, 8))
    };
    let summary: String = content
        .lines()
        .next()
        .unwrap_or(content)
        .chars()
        .take(120)
        .collect();
    let existing = engine
        .find_entities_by_name(&name, now)
        .ok()?
        .into_iter()
        .next();
    let entity_id = match existing {
        Some(entity) => {
            let facts = memnoth_engine::vault_history::current_facts(&engine, entity.id, now)
                .unwrap_or_default();
            if facts.iter().any(|fact| {
                fact["fact"]
                    .as_str()
                    .is_some_and(|text| text.trim() == content)
            }) {
                let observation_id = engine
                    .connection()
                    .query_row(
                        "SELECT id FROM observations WHERE entity_id = ?1 AND content = ?2 ORDER BY id DESC LIMIT 1",
                        rusqlite::params![entity.id, content],
                        |row| row.get::<_, i64>(0),
                    )
                    .ok();
                return Some(json!({
                    "entity": name,
                    "entity_id": entity.id,
                    "observation_id": observation_id,
                    "kind": "decision",
                }));
            }
            // A changed answer supersedes the old decision the same way
            // `vault correct` does: close the old row, keep it as history, and
            // write the new summary and answer on the successor.
            engine
                .supersede_entity(
                    entity.id,
                    Some(memnoth_engine::EntityKind::Decision),
                    Some(&name),
                    Some(&summary),
                    Some(0.9),
                    "ask answer changed",
                    now,
                )
                .ok()?
        }
        None => engine
            .add_entity_full(
                memnoth_engine::EntityKind::Decision,
                &name,
                Some(&summary),
                0.9,
                now,
                None,
                "{}",
            )
            .ok()?,
    };
    let provenance = json!({
        "agent": "ask",
        "source": "mn ask",
        "reason": format!("answer to: {}", trimmed_prompt),
    })
    .to_string();
    let observation_id = engine
        .ingest_observation_attributed(
            entity_id,
            content,
            "decision",
            0.9,
            now,
            &provenance,
            Some(now),
        )
        .ok()?;
    Some(json!({
        "entity": name,
        "entity_id": entity_id,
        "observation_id": observation_id,
        "kind": "decision",
    }))
}

fn hex_prefix(bytes: &[u8], count: usize) -> String {
    bytes
        .iter()
        .flat_map(|byte| format!("{byte:02x}").chars().collect::<Vec<_>>())
        .take(count)
        .collect()
}

/// `--json` is the shared envelope switch and wins over the format, except for
/// `jsonl`: one envelope and a stream of events cannot both own stdout.
fn format_of(ctx: &AppContext, args: &AskArgs) -> Result<Format, ErrorOutcome> {
    if ctx.json {
        if args.output_format == "jsonl" {
            return Err(ErrorOutcome::usage(
                "`--json` and `--output-format jsonl` both claim stdout; choose one",
            ));
        }
        return Ok(Format::Json);
    }
    match args.output_format.as_str() {
        "text" => Ok(Format::Text),
        "json" => Ok(Format::Json),
        "jsonl" => Ok(Format::Jsonl),
        other => Err(ErrorOutcome::usage(format!(
            "unknown output format {other:?}; use text, json, or jsonl"
        ))),
    }
}

/// One prompt, from the flag, the positional words, or a pipe.
fn read_prompt(args: &AskArgs) -> Result<String, ErrorOutcome> {
    let words = args.words.join(" ");
    let words = words.trim();
    let flag = args
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());

    if !words.is_empty() && flag.is_some() {
        return Err(ErrorOutcome::usage(
            "the prompt was given twice; use the positional form or `-p`, not both",
        ));
    }

    let prompt = if let Some(prompt) = flag {
        prompt.to_string()
    } else if !words.is_empty() {
        words.to_string()
    } else {
        if std::io::stdin().is_terminal() {
            return Err(no_prompt());
        }
        let mut input = String::new();
        std::io::stdin()
            .read_to_string(&mut input)
            .map_err(|error| {
                ErrorOutcome::usage(format!("cannot read the prompt from stdin: {error}"))
            })?;
        input.trim().to_string()
    };

    if prompt.is_empty() {
        return Err(no_prompt());
    }
    Ok(prompt)
}

fn no_prompt() -> ErrorOutcome {
    ErrorOutcome::usage("no prompt").with_fix(
        "pass it as `mn ask \"…\"`, `mn ask -p \"…\"`, or pipe it: `printf '…\\n' | mn ask`",
    )
}

/// Map a turn failure onto the documented exit table. The provider layer writes
/// prose, not a typed error, so the status it already parsed is recovered here;
/// everything else stays a typed code rather than collapsing into 1.
fn failure(error: &anyhow::Error) -> ErrorOutcome {
    provider_failure(error, "mn ask")
}

/// [`failure`] with the caller's retry command named in the fix.
pub(crate) fn provider_failure(error: &anyhow::Error, retry_command: &str) -> ErrorOutcome {
    let message = format!("{error:#}");
    let status = provider_status(&message);
    let lower = message.to_ascii_lowercase();

    if message.contains("no model configured") || message.contains("provider.model is empty") {
        return ErrorOutcome::auth(message)
            .with_fix("run `mn connect add`, or export MEMNOTH_API_KEY and MEMNOTH_MODEL");
    }
    match status {
        Some(401 | 403) => {
            return ErrorOutcome::auth(message).with_fix(format!(
                "check the provider key, then run `{retry_command}` again"
            ));
        }
        Some(402) => {
            return ErrorOutcome::auth(message)
                .with_fix("check the plan in the console, then retry");
        }
        Some(429) => {
            return ErrorOutcome::rate_limited(message)
                .with_fix("retry after the window the provider names");
        }
        Some(500..=599) => {
            return ErrorOutcome::transient(message)
                .with_fix("the provider is up but unhappy; retry shortly");
        }
        _ => {}
    }
    if message.contains("provider.base_url is not allowed")
        || message.contains("refusing the provider request")
        || message.contains("URLs with embedded credentials")
    {
        return ErrorOutcome::usage(message).with_fix("run `mn doctor` and fix provider.base_url");
    }
    if lower.contains("cannot reach")
        || lower.contains("timed out")
        || lower.contains("connection refused")
    {
        return ErrorOutcome::transient(message)
            .with_fix("check the endpoint and the network, then retry");
    }
    ErrorOutcome::new(ExitCode::Unexpected, message)
}

/// The provider says `"<url> answered <status>: …"`. Three digits after that
/// word are the status; nothing else in the sentence is trusted.
fn provider_status(message: &str) -> Option<u16> {
    let rest = message.split("answered ").nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.len() == 3 {
        digits.parse().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(flag: Option<&str>, words: &[&str]) -> AskArgs {
        AskArgs {
            words: words.iter().map(|word| word.to_string()).collect(),
            prompt: flag.map(str::to_string),
            output_format: "text".into(),
            no_store: false,
        }
    }

    #[test]
    fn a_word_prompt_and_a_flag_prompt_are_both_refused_when_both_arrive() {
        let error = read_prompt(&args(Some("one"), &["two"])).unwrap_err();
        assert_eq!(error.code, 2);
        assert!(error.message.contains("twice"), "{}", error.message);
    }

    #[test]
    fn a_status_is_read_only_from_the_answered_sentence() {
        assert_eq!(
            provider_status("https://api.example.com answered 429: slow down"),
            Some(429)
        );
        assert_eq!(provider_status("no status here"), None);
        assert_eq!(
            provider_status("answered 40: truncated"),
            None,
            "only a complete three-digit status counts"
        );
    }

    #[test]
    fn a_rate_limit_is_not_a_transient_network_failure() {
        let error = anyhow::anyhow!(
            "https://api.example.com/chat/completions answered 429 Too Many Requests: slow down"
        );
        assert_eq!(failure(&error).code, 7);
    }

    #[test]
    fn a_missing_key_is_an_auth_failure_with_a_fix() {
        let error = anyhow::anyhow!(
            "no model configured: export MEMNOTH_API_KEY (or ANTHROPIC_API_KEY) and run again"
        );
        let outcome = failure(&error);
        assert_eq!(outcome.code, 3);
        assert!(outcome.fix.unwrap().contains("mn connect add"));
        assert!(!outcome.message.contains("sk-"), "no key in the sentence");
    }

    #[test]
    fn ask_offers_only_the_read_only_tools() {
        let allowed = read_only_tools();
        let expected: Vec<String> = [
            "vault_recall",
            "vault_history",
            "vault_asof",
            "vault_contradictions",
            "kg_search",
            "kg_explore",
            "kg_impact",
            "kg_callers",
            "kg_callees",
            "kg_def",
            "kg_refs",
            "kg_status",
            "read_file",
            "get_diagnostics",
            "search_text",
        ]
        .iter()
        .map(|name| (*name).to_string())
        .collect();
        assert_eq!(allowed, expected);
        for forbidden in [
            "ask_user",
            "edit_file",
            "write_file",
            "create_dir",
            "vault_remember",
            "run_command",
            "delegate",
        ] {
            assert!(
                !allowed.iter().any(|name| name == forbidden),
                "{forbidden} must not be offered to a headless ask"
            );
        }
        assert!(
            allowed
                .iter()
                .all(|name| !name.starts_with("mcp_") && !name.starts_with("web_")),
            "no mcp_* or web_* tool may be offered: {allowed:?}"
        );
    }

    #[test]
    fn served_prompts_cannot_write_or_read_raw_files() {
        let served = served_tools();
        let ask = read_only_tools();
        assert!(served.iter().all(|name| ask.contains(name)), "{served:?}");
        assert!(served.iter().any(|name| name == "vault_recall"));
        for forbidden in ["read_file", "search_text", "edit_file", "run_command"] {
            assert!(!served.iter().any(|name| name == forbidden), "{forbidden}");
        }
    }

    #[test]
    fn the_headless_prompt_states_assumptions_instead_of_asking() {
        let prompt = turn_prompt("what changed?");
        assert!(
            prompt.contains("do not ask the user a question"),
            "{prompt}"
        );
        assert!(prompt.contains("state the assumption"), "{prompt}");
        assert!(
            prompt.ends_with("what changed?"),
            "the caller's prompt is carried verbatim after the rule: {prompt}"
        );
    }

    #[test]
    fn a_5xx_is_transient_and_a_400_is_not_mistaken_for_one() {
        let server = failure(&anyhow::anyhow!("https://x.test answered 503: down"));
        assert_eq!(server.code, 5);
        let bad = failure(&anyhow::anyhow!("https://x.test answered 400: bad body"));
        assert_eq!(bad.code, 1);
    }

    #[test]
    fn ask_gate_text_renders_exact_lines() {
        assert_eq!(render_ask_gate_text(true, ""), "allow reason=none");
        assert_eq!(render_ask_gate_text(false, ""), "deny reason=none");
        assert_eq!(render_ask_gate_text(true, "ready"), "allow reason=ready");
        assert_eq!(
            render_ask_gate_text(false, "blocked by policy"),
            "deny reason=blocked by policy"
        );
    }

    #[test]
    fn ask_gate_text_blank_reason_is_none_and_line_breaks_are_folded() {
        assert_eq!(render_ask_gate_text(true, "  \t "), "allow reason=none");
        assert_eq!(render_ask_gate_text(false, "\n"), "deny reason=none");
        assert_eq!(
            render_ask_gate_text(false, "no\napprover"),
            "deny reason=no approver"
        );
    }

    #[test]
    fn normalize_reason_exact_cases() {
        let cases: &[(&str, &str)] = &[
            // blank => none
            ("", "none"),
            ("   \t  ", "none"),
            ("\n\r\n", "none"),
            ("\u{3000}", "none"),
            // multi-line: each line-break character folds to one space
            ("no\napprover", "no approver"),
            ("a\r\nb", "a  b"),
            ("\napprover\n", "approver"),
            // padded: outer whitespace is trimmed, inner text kept
            ("  ready  ", "ready"),
            // already-normal reasons pass through byte-for-byte
            ("ready", "ready"),
            ("blocked by policy", "blocked by policy"),
            // unicode survives folding
            ("café\n☕", "café ☕"),
            ("naïve\r\nrésumé", "naïve  résumé"),
        ];
        for (input, expected) in cases {
            assert_eq!(normalize_reason(input), *expected, "input={input:?}");
        }
    }
}
