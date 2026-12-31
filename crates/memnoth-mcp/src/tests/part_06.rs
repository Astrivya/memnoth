use super::*;

/// The golden scenario from a real agent session, end to end through the
/// dispatcher: memory knows "Hostel Management System Plan", the served
/// workspace's code does not, and every surface must say so honestly instead
/// of deadlocking on the mismatch.
///
/// * three facts land through `mem_add_fact` with provenance auto-filled
///   from the handshake client (no `author`/`source` arguments sent),
/// * one `search_all` call shows the memory hit, empty code/files sections
///   and the mismatch `warnings[]` entry,
/// * `memnoth_status` echoes the served workspace and reports zero
///   unattributed facts for the vault those facts landed in,
/// * `kg_explore` on the concept resolves nothing but carries the memory
///   fallback candidate in the same response.
#[test]
fn golden_hostel_scenario_status_search_all_and_explore_fallbacks() {
    let ws = shared_workspace_root().join(format!(
        "golden-{}-{}",
        std::process::id(),
        memnoth_engine::now_ms()
    ));
    let memnoth_dir = ws.join(".memnoth");
    std::fs::create_dir_all(&memnoth_dir).unwrap();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("src").join("main.rs"),
        "fn unrelated_helper() -> u32 { 42 }\n",
    )
    .unwrap();
    let vault_path = memnoth_dir.join("vault.db");
    let engine = memnoth_engine::open_vault(&vault_path).unwrap();
    let coord = Coord::open(&vault_path).unwrap();

    // The client identity provenance must be filled from. `set_client` is
    // first-writer-wins process-wide, so read back whoever actually holds
    // the slot (this test or an earlier handshake) and assert against that.
    activity::set_client("golden-client", "1.0");
    let client_name = activity::client()
        .expect("a handshake client identity must be recorded by now")
        .0;

    let call = |id: i64, name: &str, arguments: Value| -> Value {
        let resp = handle_message_for_profile(
            &engine,
            &coord,
            Profile::Full,
            rpc(
                id,
                "tools/call",
                json!({"name": name, "arguments": arguments}),
            ),
            None,
            Some(&vault_path),
        )
        .unwrap_or_else(|| panic!("`{name}` must answer"));
        let result = &resp["result"];
        assert_ne!(
            result["isError"],
            json!(true),
            "tools/call {name} failed: {result}"
        );
        let text = result["content"][0]["text"].as_str().unwrap_or_default();
        serde_json::from_str(text)
            .unwrap_or_else(|error| panic!("tools/call {name} returned non-JSON {text:?}: {error}"))
    };

    let entity = "Hostel Management System Plan";
    for (index, content) in [
        "Hostel fee collection runs each term",
        "Hostel rooms are allotted by lottery",
        "The hostel plan needs a warden roster",
    ]
    .iter()
    .enumerate()
    {
        let added = call(
            index as i64 + 1,
            "mem_add_fact",
            json!({"entity_name": entity, "content": content}),
        );
        assert_eq!(
            added["provenance_used"]["author"].as_str(),
            Some(client_name.as_str()),
            "author must be auto-filled from the handshake client: {added}"
        );
        let source = added["provenance_used"]["source"]
            .as_str()
            .unwrap_or_else(|| panic!("provenance_used.source must be filled: {added}"));
        assert!(
            source == "mcp" || source.starts_with("mcp:"),
            "source must be the mcp default when the caller sent none: {added}"
        );
        assert!(
            added.get("unattributed").is_none() || added["unattributed"] == json!(false),
            "a fact with filled provenance must not be unattributed: {added}"
        );
    }

    // The stored shape is the one vault_history reads: the chain's author is
    // the client, so the fact is attributed on every surface.
    let history = call(10, "vault_history", json!({"name": entity}));
    let authors: Vec<&str> = history["versions"]
        .as_array()
        .expect("versions array")
        .iter()
        .filter_map(|version| version["chain"].as_array())
        .flatten()
        .filter_map(|fact| fact["author"].as_str())
        .collect();
    assert!(
        authors.len() >= 3 && authors.iter().all(|author| *author == client_name.as_str()),
        "every stored fact must read back attributed to the client: {history}"
    );

    let found = call(
        11,
        "search_all",
        json!({"query": "hostel management system"}),
    );
    let sections = found["sections"].as_array().expect("sections array");
    let section = |kind: &str| {
        sections
            .iter()
            .find(|section| section["kind"] == json!(kind))
            .unwrap_or_else(|| panic!("search_all must carry a {kind} section: {found}"))
    };
    let memory_hits = section("memory")["hits"].as_array().unwrap();
    assert!(
        memory_hits
            .iter()
            .any(|hit| hit["name"].as_str() == Some(entity)),
        "memory section must contain the hostel entity: {found}"
    );
    assert_eq!(
        section("code")["hits"].as_array().unwrap().len(),
        0,
        "code section must be empty — nothing in the workspace matches: {found}"
    );
    assert_eq!(
        section("files")["hits"].as_array().unwrap().len(),
        0,
        "files section must be empty — no file names match: {found}"
    );
    let warnings = found["warnings"].as_array().expect("warnings array");
    assert!(
        warnings
            .iter()
            .any(|warning| warning.as_str().is_some_and(|text| text
                .contains("memory describes 'Hostel Management System Plan'")
                && text.contains("no matching code or files"))),
        "the mismatch warning must name the disagreement: {found}"
    );

    let status = call(12, "memnoth_status", json!({}));
    let expected_workspace = crate::kg_tools::display_path(&ws.canonicalize().unwrap());
    assert_eq!(
        status["workspace"].as_str(),
        Some(expected_workspace.as_str()),
        "status must echo the normalized served workspace: {status}"
    );
    assert_eq!(status["profile"], json!("full"), "{status}");
    assert!(
        status["advertised_tool_count"].as_u64().unwrap_or(0) > 0,
        "status must report the advertised tool count: {status}"
    );
    assert_eq!(
        status["unattributed_facts"], 0,
        "the three golden facts are attributed, and the vault holds no others: {status}"
    );
    assert_eq!(status["total_facts"], 3, "{status}");

    let explored = call(
        13,
        "kg_explore",
        json!({
            "workspace": expected_workspace,
            "query": "hostel management system",
        }),
    );
    assert_eq!(
        explored["resolved"],
        json!(false),
        "the concept is not code — unresolved must stay false: {explored}"
    );
    let fallbacks = explored["fallbacks"]
        .as_array()
        .unwrap_or_else(|| panic!("unresolved kg_explore must carry fallbacks: {explored}"));
    assert!(
        fallbacks.iter().any(|candidate| {
            candidate["source"] == json!("memory") && candidate["name"].as_str() == Some(entity)
        }),
        "a memory fallback candidate for the entity must ride along: {explored}"
    );
    assert!(
        explored["next_step"]
            .as_str()
            .is_some_and(|text| text.contains("vault_history")),
        "next_step must point at the follow-up call: {explored}"
    );

    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn mem_add_fact_refuses_empty_names_and_facts() {
    let (engine, coord) = setup();
    for (entity_name, content) in [("   ", "y"), ("Real", ""), ("Real", "   ")] {
        let reply = handle_message(
            &engine,
            &coord,
            rpc(
                1,
                "tools/call",
                json!({
                    "name": "mem_add_fact",
                    "arguments": {"entity_name": entity_name, "content": content},
                }),
            ),
        )
        .expect("mem_add_fact must answer");
        assert_eq!(
            reply["result"]["isError"],
            json!(true),
            "empty value must be refused: entity_name={entity_name:?} content={content:?} reply={reply}"
        );
    }
    assert_eq!(
        engine.stats().unwrap().entities_total,
        0,
        "refused calls must store nothing"
    );
}

#[test]
fn next_step_arguments_are_valid_json_for_non_ascii_names() {
    let (engine, coord) = setup();
    let now = memnoth_engine::now_ms();
    let name = "नमस्ते plan";
    let entity = engine
        .add_entity(EntityKind::Other, name, 1.0, now)
        .unwrap();
    engine
        .add_observation(entity, "plan details", "fact", 1.0, now)
        .unwrap();
    let reply = handle_message(
        &engine,
        &coord,
        rpc(
            1,
            "tools/call",
            json!({"name": "search_all", "arguments": {"query": "plan"}}),
        ),
    )
    .expect("search_all must answer");
    let text = reply["result"]["content"][0]["text"]
        .as_str()
        .expect("search_all text");
    let out: Value = serde_json::from_str(text).expect("search_all JSON");
    let memory = out["sections"]
        .as_array()
        .expect("sections")
        .iter()
        .find(|section| section["kind"] == json!("memory"))
        .expect("memory section");
    let step = memory["next_step"].as_str().expect("next_step");
    assert!(
        !step.contains("\\u{"),
        "Rust debug escaping leaked into next_step: {step}"
    );
    let args = step
        .strip_prefix("vault_history ")
        .expect("vault_history call");
    let parsed: Value = serde_json::from_str(args)
        .unwrap_or_else(|error| panic!("invalid args in {step:?}: {error}"));
    assert_eq!(parsed["name"], json!(name));
}

/// `mem_related` walks edges both ways and lists each one once, cycles included.
#[test]
fn mem_related_finds_incoming_edges_and_never_repeats_one() {
    let (engine, coord) = setup();
    let now = memnoth_engine::now_ms();
    let add = |name: &str| {
        engine
            .add_entity(EntityKind::Other, name, 1.0, now)
            .unwrap()
    };
    let (web, api, auth, db, cache) =
        (add("Web"), add("Api"), add("Auth"), add("Db"), add("Cache"));
    for (source, target) in [(web, api), (api, web), (api, auth), (auth, db), (cache, db)] {
        engine
            .add_relation(source, target, "uses", 1.0, now)
            .unwrap();
    }
    let related = |entity: &str, hops: u64| -> Vec<(i64, i64)> {
        let reply = handle_message(
            &engine,
            &coord,
            rpc(
                1,
                "tools/call",
                json!({"name": "mem_related", "arguments": {"entity": entity, "hops": hops}}),
            ),
        )
        .unwrap();
        let text = reply["result"]["content"][0]["text"].as_str().unwrap();
        let out: Value = serde_json::from_str(text).unwrap();
        assert!(out.get("inferred").is_none(), "{out}");
        let mut edges: Vec<(i64, i64)> = out["edges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|edge| {
                (
                    edge["source"].as_i64().unwrap(),
                    edge["target"].as_i64().unwrap(),
                )
            })
            .collect();
        edges.sort_unstable();
        edges
    };
    let sorted = |mut edges: Vec<(i64, i64)>| {
        edges.sort_unstable();
        edges
    };

    // Nothing leaves `Db`; two entities point at it.
    assert_eq!(related("Db", 1), sorted(vec![(auth, db), (cache, db)]));
    // `Web` and `Api` point at each other, which used to repeat their edges.
    assert_eq!(
        related("Web", 2),
        sorted(vec![(web, api), (api, web), (api, auth)])
    );
    assert_eq!(
        related("Web", 3),
        sorted(vec![(web, api), (api, web), (api, auth), (auth, db)])
    );
}
