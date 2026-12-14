//! Wave-6 F136 — Production wiring for tool-definition pinning (`pinHash/v1`) at the
//! `tools/list` dispatch site in `lib.rs`.
//!
//! The pure core in [`crate::pinning`] decides; this module loads the
//! approved surface and turns the decision into the wire shapes the
//! dispatch arm returns. Configuration is two environment variables, read
//! per request (the same pattern as `web::enabled`):
//!
//! * `MEMNOTH_TOOL_PINS` — path to a file holding the approved surface: a
//!   saved `tools/list` result (`{"tools": [...]}`), a bare definition
//!   array, or a full JSON-RPC reply carrying one under `result`. Unset
//!   or blank disables the gate entirely, and `tools/list` is served
//!   exactly as before.
//! * `MEMNOTH_TOOL_PIN_MODE` — `block` (the default), `block-new`, or
//!   `report`, mapping to [`PublishMode`]. An unrecognised value refuses
//!   publication rather than silently widening the surface.
//!
//! Every failure to load or parse the pin file also refuses: a gate that
//! cannot read its pins must not publish unchecked. An allowed surface
//! carries the gate report in its `_meta` receipt; a refused one carries
//! it in the error message.

use std::path::Path;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::pinning::{GateDecision, PinSet, PublishMode, publish_gate, render_drift_text};

/// Env var naming the approved-surface file. Unset disables the gate.
pub(crate) const PINS_ENV: &str = "MEMNOTH_TOOL_PINS";
/// Env var selecting the gate policy when pins are configured.
pub(crate) const MODE_ENV: &str = "MEMNOTH_TOOL_PIN_MODE";
/// Wire key the allowed decision is stamped under in `_meta`.
pub(crate) const GATE_META_KEY: &str = "io.memnoth/toolPinGate";
/// JSON-RPC error code for a pin-gate refusal. Implementation range:
/// `-32000` and `-32001` are taken by the legacy-envelope and scope
/// errors, and `-32002` was retired with the resource errors.
const ERR_TOOL_PIN_GATE: i64 = -32003;

/// Parse `MEMNOTH_TOOL_PIN_MODE`. Unset or blank means `block`:
/// configuring pins without naming a policy is asking for drift to block.
pub(crate) fn parse_mode(raw: Option<&str>) -> Result<PublishMode> {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        None => Ok(PublishMode::BlockOnDrift),
        Some(value) => match value.to_ascii_lowercase().as_str() {
            "block" | "block-on-drift" => Ok(PublishMode::BlockOnDrift),
            "block-new" | "block-on-new-tools-only" => Ok(PublishMode::BlockOnNewToolsOnly),
            "report" | "report-only" => Ok(PublishMode::ReportOnly),
            other => bail!(
                "unknown {MODE_ENV} value {other:?}; expected one of \
                 block, block-new, report. Refusing to publish rather than \
                 guessing a policy."
            ),
        },
    }
}

/// Load the approved pins from `path`, a saved `tools/list` surface (see
/// the module docs for the accepted shapes). A file that names no tools
/// is an operator error, not an empty approval: refuse it here so the
/// failure says why instead of surfacing as every tool drifted.
pub(crate) fn load_pins(path: &Path) -> Result<PinSet> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading tool pins from {}", path.display()))?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("parsing tool pins from {}", path.display()))?;
    let surface = value.get("result").unwrap_or(&value);
    let pins = PinSet::from_tools_list(surface);
    if pins.is_empty() {
        bail!(
            "tool pins in {} name no tools; expected a saved tools/list \
             surface ({{\"tools\": [...]}})",
            path.display()
        );
    }
    Ok(pins)
}

/// The gate decision for the surface about to be published, or `None`
/// when no pins are configured (`MEMNOTH_TOOL_PINS` unset or blank) —
/// the caller then serves the surface exactly as before. Load and
/// policy failures come back as wire-ready error values: publication is
/// refused, never silently unchecked.
pub(crate) fn gate_advertised(tools: &[Value]) -> std::result::Result<Option<GateDecision>, Value> {
    let path = match std::env::var(PINS_ENV) {
        Ok(raw) if !raw.trim().is_empty() => raw.trim().to_owned(),
        _ => return Ok(None),
    };
    let decision = (|| -> Result<GateDecision> {
        let mode = parse_mode(std::env::var(MODE_ENV).ok().as_deref())?;
        let pins = load_pins(Path::new(&path))?;
        Ok(publish_gate(&pins, &json!({ "tools": tools }), mode))
    })();
    decision
        .map(Some)
        .map_err(|error| error_value(format!("tool pin gate refused: {error}")))
}

/// The JSON-RPC error object a refused decision publishes instead of the
/// surface. The message is the gate's own drift report, so the refusal
/// names every added, removed, or changed tool, not only the blocker.
pub(crate) fn refuse_error(decision: &GateDecision) -> Value {
    error_value(format!(
        "tool surface refused by pin gate (pinHash/v1):\n{}",
        render_drift_text(decision)
    ))
}

/// Stamp an allowed decision onto a `tools/list` result's `_meta`, next
/// to the server identity `complete_result` adds there. The report is
/// the deterministic gate text, so a tolerated drift (report-only, or a
/// change under block-new) is visible on the wire, not swallowed.
pub(crate) fn stamp_gate(result: &mut Value, decision: &GateDecision) {
    if let Some(object) = result.as_object_mut() {
        let meta = object.entry("_meta").or_insert_with(|| json!({}));
        if let Some(meta) = meta.as_object_mut() {
            meta.insert(
                GATE_META_KEY.to_string(),
                json!({
                    "allowed": decision.is_allowed(),
                    "report": render_drift_text(decision),
                }),
            );
        }
    }
}

fn error_value(message: String) -> Value {
    json!({ "code": ERR_TOOL_PIN_GATE, "message": message })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::pinning::Drift;

    fn definition(name: &str) -> Value {
        json!({
            "name": name,
            "description": "Record one fact.",
            "inputSchema": {"type": "object", "properties": {}},
        })
    }

    #[test]
    fn parse_mode_defaults_to_block_and_reads_each_policy() {
        use PublishMode::{BlockOnDrift, BlockOnNewToolsOnly, ReportOnly};
        assert_eq!(parse_mode(None).ok(), Some(BlockOnDrift));
        assert_eq!(parse_mode(Some("")).ok(), Some(BlockOnDrift));
        assert_eq!(parse_mode(Some(" block ")).ok(), Some(BlockOnDrift));
        assert_eq!(parse_mode(Some("BLOCK-ON-DRIFT")).ok(), Some(BlockOnDrift));
        assert_eq!(
            parse_mode(Some("block-new")).ok(),
            Some(BlockOnNewToolsOnly)
        );
        assert_eq!(
            parse_mode(Some("block-on-new-tools-only")).ok(),
            Some(BlockOnNewToolsOnly)
        );
        assert_eq!(parse_mode(Some("report")).ok(), Some(ReportOnly));
        assert_eq!(parse_mode(Some("report-only")).ok(), Some(ReportOnly));
    }

    #[test]
    fn parse_mode_refuses_an_unknown_value() {
        let error = parse_mode(Some("yolo")).unwrap_err().to_string();
        assert!(error.contains(MODE_ENV), "{error}");
        assert!(error.contains("block"), "{error}");
    }

    fn write_pins(label: &str, contents: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "memnoth-pin-gate-{label}-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, contents).expect("writing the pin fixture");
        path
    }

    #[test]
    fn load_pins_reads_a_saved_tools_list_surface() {
        let surface = json!({ "tools": [definition("mem_add_fact")] });
        let path = write_pins("surface", &surface.to_string());
        let pins = load_pins(&path).expect("saved surface loads");
        let _ = std::fs::remove_file(&path);
        assert_eq!(pins.len(), 1);
        assert_eq!(
            pins.get("mem_add_fact"),
            crate::pinning::PinSet::from_tools_list(&surface)
                .get("mem_add_fact")
                .map(str::to_owned)
                .as_deref()
        );

        // A bare definition array and a full JSON-RPC reply pin the same set.
        let bare = write_pins("bare", &json!([definition("mem_add_fact")]).to_string());
        let wrapped = write_pins(
            "wrapped",
            &json!({ "jsonrpc": "2.0", "id": 1, "result": surface }).to_string(),
        );
        assert_eq!(load_pins(&bare).expect("bare array loads"), pins);
        assert_eq!(load_pins(&wrapped).expect("reply loads"), pins);
        let _ = std::fs::remove_file(&bare);
        let _ = std::fs::remove_file(&wrapped);
    }

    #[test]
    fn load_pins_refuses_missing_empty_and_malformed_files() {
        let missing = std::path::Path::new("memnoth-pin-gate-does-not-exist.json");
        assert!(load_pins(missing).is_err(), "missing file must refuse");

        let empty = write_pins("empty", &json!({ "tools": [] }).to_string());
        let error = load_pins(&empty).unwrap_err().to_string();
        let _ = std::fs::remove_file(&empty);
        assert!(error.contains("name no tools"), "{error}");

        let malformed = write_pins("malformed", "{not json");
        assert!(load_pins(&malformed).is_err(), "malformed JSON must refuse");
        let _ = std::fs::remove_file(&malformed);
    }

    #[test]
    fn refuse_error_carries_the_gate_code_and_drift_report() {
        let decision = GateDecision::Refuse {
            drift: vec![Drift {
                tool: "mem_add_fact".to_string(),
                expected: Some("old".to_string()),
                actual: Some("new".to_string()),
            }],
        };
        let error = refuse_error(&decision);
        assert_eq!(error["code"], json!(ERR_TOOL_PIN_GATE));
        assert_eq!(
            error["message"],
            json!(
                "tool surface refused by pin gate (pinHash/v1):\n\
                   allowed=false\nmem_add_fact changed"
            )
        );
    }

    #[test]
    fn stamp_gate_leaves_the_tools_and_adds_the_receipt() {
        let decision = GateDecision::Allow {
            drift: vec![Drift {
                tool: "mem_add_fact".to_string(),
                expected: Some("old".to_string()),
                actual: Some("new".to_string()),
            }],
        };
        let mut result = json!({ "tools": [definition("mem_add_fact")] });
        stamp_gate(&mut result, &decision);
        assert_eq!(result["tools"][0]["name"], json!("mem_add_fact"));
        assert_eq!(result["_meta"][GATE_META_KEY]["allowed"], json!(true));
        assert_eq!(
            result["_meta"][GATE_META_KEY]["report"],
            json!("allowed=true\nmem_add_fact changed"),
            "tolerated drift stays visible on an allowed surface"
        );
    }
}
