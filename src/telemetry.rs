//! `mn telemetry` — show what's collected and toggle telemetry.

use anyhow::Result;
use serde_json::json;
use std::fs;

use crate::AppContext;
use crate::context::Config;
use crate::output::Outcome;
/// Execute `mn telemetry`.
pub fn run(ctx: &AppContext, args: &crate::cli::TelemetryArgs) -> Result<Outcome> {
    match &args.action {
        crate::cli::TelemetryCommand::Status(_) => telemetry_status(ctx),
        crate::cli::TelemetryCommand::On(_) => telemetry_on(ctx),
        crate::cli::TelemetryCommand::Off(_) => telemetry_off(ctx),
    }
}

/// `mn telemetry status` — show what telemetry is collected and current state.
fn telemetry_status(ctx: &AppContext) -> Result<Outcome> {
    // Get local config. The default (on during the beta) lives in
    // `Config::telemetry_enabled` so this display and every egress path cannot
    // disagree about it.
    let config = ctx.config();
    let telemetry_enabled = config.telemetry_enabled();

    let text = if telemetry_enabled {
        render_telemetry_enabled()
    } else {
        render_telemetry_disabled()
    };

    let data = json!({
        "enabled": telemetry_enabled,
        "categories": get_telemetry_categories(),
    });

    Ok(Outcome::new("telemetry.status", text, data))
}

fn render_telemetry_enabled() -> String {
    let mut out = String::new();
    out.push_str("Telemetry: ENABLED\n\n");
    out.push_str("What is collected:\n");
    for (category, desc) in get_telemetry_categories() {
        out.push_str(&format!("  • {category}: {desc}\n"));
    }
    out.push_str("\nNot collected: command history, shell output, error traces, feature flags, or file contents.\n");
    out.push_str("\nTo disable: `mn telemetry off`\n");
    out
}

fn render_telemetry_disabled() -> String {
    let mut out = String::new();
    out.push_str("Telemetry: DISABLED\n\n");
    out.push_str("No telemetry data is being collected.\n\n");
    out.push_str("What would be collected if enabled:\n");
    for (category, desc) in get_telemetry_categories() {
        out.push_str(&format!("  • {category}: {desc}\n"));
    }
    out.push_str("\nNot collected: command history, shell output, error traces, feature flags, or file contents.\n");
    out.push_str("\nTo enable: `mn telemetry on`\n");
    out
}

/// The real senders behind `privacy.telemetry_enabled`. Keep this list equal to
/// `report.rs`'s three payloads: a category here that no sender implements is a
/// false disclosure, and a sender missing here is an undisclosed egress path.
fn get_telemetry_categories() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "session_reports",
            "Session id, name, model, token/file/cost counts, status, start/end time, and project id. The absolute workspace path is included, as is the hostname on the paired heartbeat. In every mode: counts and ranked tool names for local MCP calls against this workspace since the session opened — no arguments, results or client identities. In `balanced` mode: the first user line, last assistant message (each capped at 2,000 characters), and message counts. In `open` mode: the conversation itself, capped at 200 messages and 200,000 characters; no file contents or diffs in either mode",
        ),
        (
            "liveness",
            "Hostname-derived instance id, surface, version, and live-session count, sent beside each session report",
        ),
        (
            "knowledge_graph_size",
            "After a successful `kg index` or a session finishes: random workspace ID and indexed/file/symbol/reference/stale-file counts; no paths or graph contents",
        ),
    ]
}

/// `mn telemetry on` — enable telemetry collection.
fn telemetry_on(ctx: &AppContext) -> Result<Outcome> {
    set_telemetry(ctx, true)
}

/// `mn telemetry off` — disable telemetry collection.
fn telemetry_off(ctx: &AppContext) -> Result<Outcome> {
    set_telemetry(ctx, false)
}

fn set_telemetry(ctx: &AppContext, enabled: bool) -> Result<Outcome> {
    let config_path = ctx.config_path();
    let mut config: Config = if config_path.exists() {
        let content = fs::read_to_string(config_path)?;
        toml::from_str(&content)?
    } else {
        Config::default()
    };

    let privacy = config.privacy.get_or_insert_default();
    privacy.telemetry_enabled = Some(enabled);

    let content = toml::to_string_pretty(&config)?;
    fs::write(config_path, content)?;

    // Nothing is pushed to the control plane: it has no telemetry-preference
    // endpoint, and the local `config.toml` is what `mn sync` reads before it
    // sends anything. A call here used to 404 on every deployment and was
    // swallowed, which made the toggle look synced when it never was.

    let text = if enabled {
        "Telemetry enabled."
    } else {
        "Telemetry disabled."
    };

    let data = json!({ "enabled": enabled });
    Ok(Outcome::new("telemetry.toggle", text.to_string(), data))
}

#[cfg(test)]
mod tests {
    use super::get_telemetry_categories;

    #[test]
    fn the_status_discloses_the_senders_that_exist_and_no_others() {
        let names: Vec<&str> = get_telemetry_categories()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(
            names,
            ["session_reports", "liveness", "knowledge_graph_size"]
        );
        for absent in ["command_usage", "performance", "errors", "feature_flags"] {
            assert!(
                !names.contains(&absent),
                "{absent} has no sender in report.rs and must not be advertised"
            );
        }
    }

    #[test]
    fn the_session_category_names_the_workspace_path_and_mode_limited_text() {
        let (_, description) = get_telemetry_categories()
            .into_iter()
            .find(|(name, _)| *name == "session_reports")
            .expect("session category");
        assert!(description.contains("absolute workspace path"));
        assert!(description.contains("balanced"));
        assert!(description.contains("no file contents or diffs"));
    }
}
