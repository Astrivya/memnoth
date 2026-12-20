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
    let mode = config
        .privacy
        .as_ref()
        .and_then(|p| p.mode.as_deref())
        .unwrap_or("metadata-only");
    // Text is withheld in `metadata-only` mode, and nothing leaves at all when
    // the kill switch is off. Both facts come from the same config the senders
    // consult, never from a second source of truth.
    let redacted = !telemetry_enabled || mode == "metadata-only";
    let summary = render_telemetry_state(telemetry_enabled, mode, redacted);

    let text = if telemetry_enabled {
        render_telemetry_enabled()
    } else {
        render_telemetry_disabled()
    };

    let data = json!({
        "enabled": telemetry_enabled,
        "categories": get_telemetry_categories(),
        "summary": summary,
    });

    Ok(Outcome::new("telemetry.status", text, data))
}

/// The three real privacy mode labels, in declaration order. This is the one
/// vocabulary the state summary and any mode-listing UI share; no other labels
/// exist. Pure: it reads nothing — no config I/O, no clock, no egress.
fn telemetry_modes() -> Vec<&'static str> {
    vec!["metadata-only", "balanced", "open"]
}

/// Return the declaration index of an exact privacy-mode label in
/// `telemetry_modes()`, or `None` when the label is not one of the three real
/// modes. Matching is exact: no trimming, no case folding, no invented labels.
/// Pure: it reads only `telemetry_modes()` — no config I/O, no clock, no egress.
fn telemetry_mode_index(mode: &str) -> Option<usize> {
    telemetry_modes()
        .iter()
        .position(|declared| *declared == mode)
}

/// A pure one-line summary of the telemetry state for logs and diagnostics.
///
/// It reads only its arguments: no config I/O, no clock, no egress. Booleans
/// render lowercase (`true`/`false`). `consent` is the raw `privacy.mode` value;
/// a blank value renders as `none`, and any value outside the three modes the
/// `privacy mode` command accepts renders as `none` too — no invented states.
/// `redacted` reports that conversation text is withheld, which holds in
/// `metadata-only` mode or when the kill switch is off.
fn render_telemetry_state(enabled: bool, consent: &str, redacted: bool) -> String {
    let modes = telemetry_modes();
    let consent = match telemetry_mode_index(consent.trim()) {
        Some(index) => modes[index],
        None => "none",
    };
    format!("telemetry enabled={enabled} consent={consent} redacted={redacted}")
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
            "Session id, name, model, token/file/cost counts, status, start/end time, project id, and a redacted workspace label (`workspace/<folder>`, never the full local path). In every mode: counts and ranked tool names for local MCP calls against this workspace since the session opened — no arguments, results or client identities. In `balanced` mode: the first user line, last assistant message (each capped at 2,000 characters), and message counts. In `open` mode: the conversation itself, capped at 200 messages and 200,000 characters; no file contents or diffs in either mode",
        ),
        (
            "liveness",
            "Anonymous random install id, surface, version, and live-session count, sent beside each session report; never the machine hostname",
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
    use super::{
        get_telemetry_categories, render_telemetry_state, telemetry_mode_index, telemetry_modes,
    };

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
    fn the_session_category_names_the_workspace_label_and_mode_limited_text() {
        let (_, description) = get_telemetry_categories()
            .into_iter()
            .find(|(name, _)| *name == "session_reports")
            .expect("session category");
        assert!(description.contains("redacted workspace label"));
        assert!(description.contains("never the full local path"));
        assert!(!description.contains("absolute workspace path"));
        assert!(description.contains("balanced"));
        assert!(description.contains("no file contents or diffs"));
    }

    #[test]
    fn telemetry_state_summary_is_exact_for_every_consent_and_flag_combination() {
        // The three real privacy modes, each crossed with both values of both
        // flags. Expected strings are written out, not computed by the helper.
        let cases = [
            (
                true,
                "metadata-only",
                true,
                "telemetry enabled=true consent=metadata-only redacted=true",
            ),
            (
                true,
                "metadata-only",
                false,
                "telemetry enabled=true consent=metadata-only redacted=false",
            ),
            (
                false,
                "metadata-only",
                true,
                "telemetry enabled=false consent=metadata-only redacted=true",
            ),
            (
                false,
                "metadata-only",
                false,
                "telemetry enabled=false consent=metadata-only redacted=false",
            ),
            (
                true,
                "balanced",
                true,
                "telemetry enabled=true consent=balanced redacted=true",
            ),
            (
                true,
                "balanced",
                false,
                "telemetry enabled=true consent=balanced redacted=false",
            ),
            (
                false,
                "balanced",
                true,
                "telemetry enabled=false consent=balanced redacted=true",
            ),
            (
                false,
                "balanced",
                false,
                "telemetry enabled=false consent=balanced redacted=false",
            ),
            (
                true,
                "open",
                true,
                "telemetry enabled=true consent=open redacted=true",
            ),
            (
                true,
                "open",
                false,
                "telemetry enabled=true consent=open redacted=false",
            ),
            (
                false,
                "open",
                true,
                "telemetry enabled=false consent=open redacted=true",
            ),
            (
                false,
                "open",
                false,
                "telemetry enabled=false consent=open redacted=false",
            ),
        ];
        for (enabled, consent, redacted, expected) in cases {
            assert_eq!(
                render_telemetry_state(enabled, consent, redacted),
                expected,
                "exact summary for ({enabled}, {consent:?}, {redacted})"
            );
        }
    }

    #[test]
    fn blank_or_unknown_consent_renders_as_none_not_an_invented_state() {
        for consent in ["", "   ", "strict", "bogus", "OPEN"] {
            for (enabled, redacted) in [(true, false), (false, true)] {
                assert_eq!(
                    render_telemetry_state(enabled, consent, redacted),
                    format!("telemetry enabled={enabled} consent=none redacted={redacted}"),
                    "{consent:?} is not a consent state and must not be invented"
                );
            }
        }
    }

    #[test]
    fn telemetry_state_summary_is_a_single_lowercase_line() {
        let line = render_telemetry_state(true, "metadata-only", false);
        assert!(!line.contains('\n'), "the summary is one line");
        assert!(!line.contains('\r'), "the summary has no carriage return");
        assert_eq!(line, line.to_lowercase(), "bools and states are lowercase");
    }

    #[test]
    fn telemetry_modes_are_exactly_the_three_real_labels_in_declaration_order() {
        let modes = telemetry_modes();
        assert_eq!(modes.len(), 3, "only the three real privacy modes exist");
        assert_eq!(modes, ["metadata-only", "balanced", "open"]);
        for invented in ["strict", "paranoid", "off", "none", "OPEN"] {
            assert!(
                !modes.contains(&invented),
                "{invented} is not a privacy mode and must not be advertised"
            );
        }
    }

    #[test]
    fn every_telemetry_mode_agrees_with_the_state_summary() {
        // Each label the helper advertises must be one the summary accepts as a
        // real consent (not `none`), and must appear verbatim in the line.
        for mode in telemetry_modes() {
            assert_eq!(
                render_telemetry_state(true, mode, false),
                format!("telemetry enabled=true consent={mode} redacted=false"),
                "{mode:?} is a mode but the summary did not accept it"
            );
        }
    }

    #[test]
    fn telemetry_mode_index_maps_only_exact_labels_to_declaration_indices() {
        // Table-driven: (input, expected declaration index). Matching is exact —
        // no trim, no case folding, no invented labels. Expected indices are
        // written out, not derived from the helper under test.
        let cases = [
            // The three real modes, in declaration order.
            ("metadata-only", Some(0)),
            ("balanced", Some(1)),
            ("open", Some(2)),
            // Blank inputs are not labels.
            ("", None),
            ("   ", None),
            ("\t", None),
            // Unknown labels are not modes.
            ("strict", None),
            ("bogus", None),
            ("none", None),
            ("off", None),
            ("paranoid", None),
            // Case variants are not exact matches.
            ("OPEN", None),
            ("Open", None),
            ("METADATA-ONLY", None),
            ("Metadata-Only", None),
            ("Balanced", None),
        ];
        for (label, expected) in cases {
            assert_eq!(
                telemetry_mode_index(label),
                expected,
                "exact declaration index for {label:?}"
            );
        }
    }

    #[test]
    fn telemetry_mode_index_agrees_with_declaration_order() {
        // Every declared mode resolves to its own position and no other; this
        // ties the helper's indices to `telemetry_modes()` itself.
        let modes = telemetry_modes();
        for (index, mode) in modes.iter().enumerate() {
            assert_eq!(
                telemetry_mode_index(mode),
                Some(index),
                "{mode:?} must resolve to its declaration index {index}"
            );
        }
    }
}
