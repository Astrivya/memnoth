//! `/btw <question>` — side question; not persisted in the transcript.
//!
//! The answer is a one-off provider turn with no history and a read-only
//! toolbox: it can read the workspace, it cannot see the conversation, there
//! is no `ask_user` questioner wired here, and nothing it produces is written
//! to the session JSONL.

use anyhow::{Result, bail};
use serde_json::json;

use crate::context::AppContext;
use crate::output::{ErrorOutcome, Outcome};
use crate::provider;

/// The only tools a `/btw` side turn may call: reads over the vault, the code
/// graph and the workspace files. Write tools, `ask_user`, `delegate`,
/// `run_command` and every `mcp_*` / `web_*` tool are excluded — this turn
/// has no questioner and no approver behind it.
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
    "search_text",
];

fn read_only_tools() -> Vec<String> {
    READ_ONLY_TOOLS
        .iter()
        .map(|name| (*name).to_string())
        .collect()
}

/// The side question as the model sees it: the person's words, with the
/// no-ask rule in front of them. `/btw` wires no questioner, so an unclear
/// question is answered on a stated assumption rather than by asking back.
fn side_prompt(question: &str) -> String {
    format!(
        "This is a side question (/btw) with no way to ask you a follow-up: do not ask the \
         user a question and do not request approval. Answer directly, and if something is \
         unclear state your assumption instead of asking.\n\n{question}"
    )
}

/// `/btw <question>` — side question, not persisted.
pub fn run(ctx: &AppContext, question: &str) -> Result<Outcome, ErrorOutcome> {
    btw(ctx, question).map_err(|error| ErrorOutcome::from_anyhow(&error))
}

fn btw(ctx: &AppContext, question: &str) -> Result<Outcome> {
    if question.trim().is_empty() {
        bail!("btw needs a question — usage: /btw <question>");
    }
    let settings = provider::Settings::load(&ctx.config)?;
    if !settings.ready() {
        bail!(
            "no model configured ({}) — /btw needs one; /models connects a provider",
            settings.key_hint()
        );
    }

    let mut tools = provider::Toolbox::new(ctx);
    let mut silent = |_line: &str| {};
    let prompt = side_prompt(question.trim());
    let allowed = read_only_tools();
    let answer = provider::run_turn_scoped(
        &settings,
        &ctx.root,
        &[],
        &prompt,
        &mut tools,
        &mut silent,
        "",
        &mut |_| {},
        &allowed,
    )?;

    Ok(Outcome::new(
        "btw",
        format!("{}\n\n(not saved to this session)", answer.text.trim()),
        json!({
            "verb": "btw",
            "available": true,
            "answer": answer.text,
            "persisted": false,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn btw_offers_only_the_read_only_tools() {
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
            "search_text",
        ]
        .iter()
        .map(|name| (*name).to_string())
        .collect();
        assert_eq!(allowed, expected);
        for forbidden in [
            "ask_user",
            "edit_file",
            "create_dir",
            "vault_remember",
            "run_command",
            "delegate",
        ] {
            assert!(
                !allowed.iter().any(|name| name == forbidden),
                "{forbidden} must not be offered to a /btw side turn"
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
    fn the_side_prompt_states_assumptions_instead_of_asking() {
        let prompt = side_prompt("why is this red?");
        assert!(
            prompt.contains("do not ask the user a question"),
            "{prompt}"
        );
        assert!(
            prompt.contains("state your assumption instead of asking"),
            "{prompt}"
        );
        assert!(
            prompt.ends_with("why is this red?"),
            "the question is carried verbatim after the rule: {prompt}"
        );
    }
}
