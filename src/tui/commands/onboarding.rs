//! `/onboarding` — the tour is a screen, not a stream.
//!
//! `mn onboarding` on a terminal opens the tour over a session
//! (`tui::run_tour`), and `/onboarding` opens the same tour over the session
//! already running. Piped or `--json` there is nothing to draw, so the answer
//! says that instead of printing paragraphs as if a page had been shown.

use anyhow::Result;

use crate::context::AppContext;
use crate::output::{ErrorOutcome, Outcome};

/// `/onboarding` without a terminal.
pub fn run(_ctx: &AppContext) -> Result<Outcome, ErrorOutcome> {
    Ok(Outcome::new(
        "onboarding",
        concat!(
            "onboarding\n",
            "  status: needs a terminal\n",
            "  the tour is a full-screen page, and this invocation has none\n",
            "  meanwhile: run `mn onboarding` in a terminal, or `/onboarding` inside a session"
        ),
        serde_json::json!({
            "verb": "onboarding",
            "available": false,
            "needs": "a terminal",
            "alternative": "run `mn onboarding` in a terminal, or `/onboarding` inside a session",
        }),
    ))
}
