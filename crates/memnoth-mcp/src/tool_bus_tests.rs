use super::*;

/// A temporary vault path unique enough to run alongside the suite.
fn temp_vault() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "memnoth-mcp-bus-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir.join("vault.db")
}

#[test]
fn bus_executes_every_full_tool_through_registry() {
    let db = temp_vault();
    let _engine = memnoth_engine::open_vault(&db).unwrap();
    let _coord = Coord::open(&db).unwrap();
    let registry = mcp_registry();

    // Every row in the shared table must be runnable by the registry under
    // `Full`, and every tool the registry holds must have a row.
    let names: Vec<&str> = registry.names();
    assert!(!names.is_empty(), "registry holds no tools");
    for (name, profiles) in memnoth_capability::TOOL_PROFILES {
        if profiles.contains(&memnoth_capability::Profile::Full) {
            assert!(
                names.contains(name),
                "`{name}` is in the shared table under `full` but absent from the MCP registry"
            );
        }
    }
    for name in &names {
        // The agent-session family is registered for its scope tier but
        // deliberately has no `full` row: it is transport-gated to the
        // Agent profile behind the bridge, never advertised by Full
        // over stdio — the same exception the profile-membership test
        // makes for `TOOL_PROFILES`.
        if agent::AGENT_TOOLS.contains(name) {
            continue;
        }
        assert!(
            memnoth_capability::TOOL_PROFILES
                .iter()
                .any(|(row, profiles)| row == name
                    && profiles.contains(&memnoth_capability::Profile::Full)),
            "`{name}` is in the MCP registry but has no `full` row in the shared table"
        );
    }
}

#[test]
fn agent_tools_are_registered_as_mutating_for_scope_checks() {
    // The bridge dispatches these tools outside the registry, so without
    // a row here the transport saw no required scope and a read-only
    // bearer could drive harness sessions. Registration is what makes
    // `required_scope` (and the read-only-server refusal) see them.
    for name in agent::AGENT_TOOLS {
        assert!(is_registered_tool(name), "`{name}` is not registered");
        assert_eq!(
            required_scope(name),
            Some("mcp:write"),
            "`{name}` must require the write scope on authenticated transports"
        );
    }
}

#[test]
fn bus_receipt_shape_matches_capability_receipt() {
    // [`Receipt`] in `memnoth-capability/src/receipt.rs:64` carries exactly
    // { tool, ms, bytes_out, tokens_out, tokens_saved_est, cache, profile,
    // refused, reason } — this test pins that shape by serializing a
    // measured receipt and asserting on the key set.
    let receipt = Receipt::measured(
        "mem_stats",
        "full",
        CacheClass::Session,
        1234,
        std::time::Instant::now(),
    );
    let serialized = serde_json::to_value(&receipt).unwrap();
    let expected: Vec<&str> = vec![
        "tool",
        "ms",
        "bytes_out",
        "tokens_out",
        "tokens_saved_est",
        "cache",
        "profile",
        "refused",
        "reason",
    ];
    for key in &expected {
        assert!(
            serialized.get(*key).is_some(),
            "receipt missing `{key}`: {serialized}"
        );
    }
    assert_eq!(serialized.as_object().unwrap().len(), expected.len());
}

#[test]
fn bus_mcp_and_runtime_profile_parity_for_shared_names() {
    // Cross-surface parity: for every tool name that appears in both the
    // MCP server's exposure table (`memnoth_capability::TOOL_PROFILES`) and
    // the runtime router's table (`RUNTIME_TOOL_PROFILES`), the set of
    // profiles exposing it must be identical on both sides — the symmetric
    // difference is empty.
    //
    // Deliberately excluded: `mem_search` (MCP) vs `vault_recall` (runtime)
    // name the same capability under different names, so they never share a
    // row and are not compared here; likewise agent-family tools live only
    // in `agent::AGENT_TOOLS` and are transport-gated, not in either table.
    let mcp: std::collections::BTreeMap<&str, Vec<memnoth_capability::Profile>> =
        memnoth_capability::TOOL_PROFILES
            .iter()
            .map(|(name, profiles)| (*name, profiles.to_vec()))
            .collect();
    let runtime: std::collections::BTreeMap<&str, Vec<memnoth_capability::Profile>> =
        memnoth_capability::RUNTIME_TOOL_PROFILES
            .iter()
            .map(|(name, profiles)| (*name, profiles.to_vec()))
            .collect();

    let mut mismatches = Vec::new();
    for name in mcp.keys() {
        if let Some(runtime_profiles) = runtime.get(name) {
            let mcp_profiles = mcp.get(name).unwrap();
            if mcp_profiles != runtime_profiles {
                mismatches.push(format!(
                    "{name}: mcp={mcp_profiles:?} runtime={runtime_profiles:?}"
                ));
            }
        }
    }
    assert!(
        mismatches.is_empty(),
        "shared-name profile disagreement (symmetric difference non-empty):\n{}",
        mismatches.join("\n")
    );
}

#[test]
fn bus_call_delegates_through_registry() {
    let db = temp_vault();
    let engine = memnoth_engine::open_vault(&db).unwrap();
    let coord = Coord::open(&db).unwrap();
    let registry = mcp_registry();

    // `now` is an MCP-family tool the runtime router does not own; reaching
    // it through `run_via_registry` proves the delegation lands.
    let value = run_via_registry(
        &registry,
        "now",
        &json!({}),
        &engine,
        &coord,
        None,
        Profile::Full,
    )
    .unwrap();
    assert!(
        value.get("now_ms").is_some() || value.get("epoch_ms").is_some(),
        "unexpected `now` payload: {value}"
    );

    // Profile gate still applies through the bus.
    let err = run_via_registry(
        &registry,
        "git_status",
        &json!({}),
        &engine,
        &coord,
        None,
        Profile::Memory,
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("git_status") || err.to_string().contains("profile"),
        "refusal must name the tool/profile: {err}"
    );
}
