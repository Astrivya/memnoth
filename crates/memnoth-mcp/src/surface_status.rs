//! Human-readable surface status, assembled from the subsystems' own pure
//! renderers.
//!
//! A doctor probe has no live graph, vault query or credential in hand, so the
//! subsystems that would need one report their neutral state here (zero counts,
//! `false` flags). The point of routing through each module's formatter is that
//! the status listing and the module's own diagnostics can never drift into two
//! different line shapes.

/// Render the whole MCP surface as one newline-joined status block, one line per
/// subsystem, in a stable order.
///
/// Every line comes from that subsystem's own pure renderer, so a host or a
/// `doctor` surface that prints this block reports exactly what the subsystem
/// would render on its own. Subsystems with no live instance during a probe
/// (graph, index, tasks, recall, OAuth credentials, policy decisions) render
/// their neutral state; the tool-list lines use the real declarations.
pub fn render_surface_status() -> String {
    let agent_tools: Vec<String> = crate::agent::AGENT_TOOLS
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    let visible_tools = crate::Profile::Full.tool_names();
    let declared = crate::declared_names();
    let web_tools: Vec<String> = declared
        .iter()
        .filter(|name| crate::web::is_web_tool(name))
        .cloned()
        .collect();
    let no_paths: Vec<String> = Vec::new();

    let lines = [
        crate::agent::render_agent_tools(&agent_tools),
        crate::visible::render_visible_tools(&visible_tools),
        crate::web::render_web_tools(&web_tools),
        crate::tools_agent::render_tool_manifest(&declared),
        crate::kg_index::render_kg_index_status(&no_paths),
        crate::cli_graph::render_cli_graph_stats(0, 0, 0),
        crate::resource_templates::render_resource_templates(&no_paths),
        crate::symbol_resource::render_symbol_resource("", 0),
        crate::oauth::render_oauth_status(false, false),
        crate::policy::render_policy_state(true, ""),
        crate::recall_budget::render_recall_budget(0, 0),
        crate::tasks::render_task_summary(0, 0),
    ];
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::render_surface_status;

    #[test]
    fn surface_status_carries_every_subsystem_line() {
        let status = render_surface_status();
        for prefix in [
            "agent tools=",
            "visible=",
            "web tools=",
            "tools=",
            "kg indexes=",
            "graph generations=",
            "templates=",
            "symbol ",
            "oauth configured=",
            "allow reason=",
            "recall used=",
            "tasks pending=",
        ] {
            assert!(
                status.lines().any(|line| line.starts_with(prefix)),
                "missing a line starting with {prefix:?} in:\n{status}"
            );
        }
    }

    #[test]
    fn surface_status_has_no_trailing_newline_and_stable_order() {
        let status = render_surface_status();
        assert!(!status.ends_with('\n'));
        assert_eq!(status, render_surface_status());
        let first = status.lines().next().expect("status is not empty");
        assert!(first.starts_with("agent tools="), "{first}");
    }
}
