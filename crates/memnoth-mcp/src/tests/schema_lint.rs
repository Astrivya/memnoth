//! Schema lint over every profile's advertised tools (MC-23 slice 1).
//!
//! These tests pin the shape a host receives from `tools/list` — names,
//! descriptions, flat closed-by-intent inputs, annotations, typed envelopes
//! and the published per-profile byte costs — so the safety that today comes
//! from the builder's shape becomes a tested invariant instead of an accident
//! of construction. Rules are labelled L1–L12 after the host-compatibility
//! audit that specified them.
//!
//! Slice 1 is test-only. Where a rule fails today the test pins the *exact*
//! current gap set and says so in a `KNOWN GAP` comment: the pin passes now,
//! fails the moment the gap is fixed (forcing the pin to be inverted in the
//! same change), and fails if a new violation appears outside the pinned set.
//! Fixing a gap means flipping the pinned assertion here, not deleting it.

use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// Root keys an input or output schema may carry. Anything else — a root
/// composition keyword in particular — is outside the subset a strict host
/// converter is known to accept (L4).
const ALLOWED_ROOT_KEYS: &[&str] = &[
    "$schema",
    "type",
    "properties",
    "required",
    "additionalProperties",
];

/// Composition keywords that must not appear at any depth of an input schema
/// (L4). A host that rejects or silently drops a tool carrying one of these
/// at the root never shows the tool to the model at all.
const COMPOSITION_KEYS: &[&str] = &[
    "allOf", "oneOf", "anyOf", "not", "if", "then", "else", "$ref", "$defs",
];

fn bytes_of(tools: &[Value]) -> usize {
    serde_json::to_string(tools)
        .expect("tool definitions serialize")
        .len()
}

/// The exposure projection with the egress opt-in made explicit, rather than
/// read from the process environment (L10). Mirrors the gate in `web.rs`;
/// one test below asserts the mirror and the real gate still agree.
fn advertised_with_web(profile: Profile, web_enabled: bool) -> Vec<Value> {
    visible_tools(profile)
        .into_iter()
        .filter(|tool| {
            web_enabled
                || tool["name"]
                    .as_str()
                    .map(|name| !crate::web::is_web_tool(name))
                    .unwrap_or(true)
        })
        .collect()
}

/// Every distinct tool any profile can advertise, deduplicated by name.
/// The `BTreeMap` makes the union sorted, so collected sets below come out
/// in the order the pinned assertions list them.
///
/// The raw catalogues are chained in as well: a tool hidden behind the
/// hatch in every profile that carries it (the code-graph family overflows
/// its cap exactly where those verbs live) is advertised nowhere directly,
/// but its definition is still a schema a caller can reach — and lint that
/// cannot see it would miss, for example, its `direction` enum.
fn schema_lint_tools() -> Vec<Value> {
    let mut by_name: BTreeMap<String, Value> = BTreeMap::new();
    for (_, profile) in PROFILE_TABLE {
        for tool in visible_tools(*profile)
            .into_iter()
            .chain(crate::web::advertised_tools(*profile))
            .chain(tool_definitions())
            .chain(tools_agent::tool_definitions())
            .chain(agent_tool_definitions())
        {
            if let Some(name) = tool["name"].as_str() {
                by_name.insert(name.to_string(), tool);
            }
        }
    }
    by_name.into_values().collect()
}

fn tool_names_of(tools: &[Value]) -> Vec<String> {
    let mut names: Vec<String> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_string))
        .collect();
    names.sort();
    names
}

fn composition_hits(value: &Value, path: &str, hits: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let child_path = format!("{path}.{key}");
                if COMPOSITION_KEYS.contains(&key.as_str()) {
                    hits.push(child_path.clone());
                }
                composition_hits(child, &child_path, hits);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                composition_hits(item, &format!("{path}[{index}]"), hits);
            }
        }
        _ => {}
    }
}

fn type_array_hits(value: &Value, path: &str, hits: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let child_path = format!("{path}.{key}");
                if key == "type" && child.is_array() {
                    hits.push(path.to_string());
                }
                type_array_hits(child, &child_path, hits);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                type_array_hits(item, &format!("{path}[{index}]"), hits);
            }
        }
        _ => {}
    }
}

/// L1 — names: charset, uniqueness per profile, and length budgets a host
/// namespace prefix cannot break. The bare ≤32 bound is a review forcing
/// function for new names, not a protocol limit.
#[test]
fn schema_lint_names_unique_and_within_host_budgets() {
    for (_, profile) in PROFILE_TABLE {
        for (label, tools) in [
            ("visible", visible_tools(*profile)),
            (
                "advertised with egress off",
                advertised_with_web(*profile, false),
            ),
            (
                "advertised with egress on",
                advertised_with_web(*profile, true),
            ),
        ] {
            let names = tool_names_of(&tools);
            let unique: BTreeSet<&String> = names.iter().collect();
            assert_eq!(
                unique.len(),
                names.len(),
                "{profile:?} ({label}) advertises a duplicate tool name: {names:?}"
            );
        }
    }

    for tool in schema_lint_tools() {
        let name = tool["name"].as_str().expect("every tool is named");
        assert!(
            !name.is_empty()
                && name.len() <= 128
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')),
            "tool name `{name}` is outside the portable charset/budget"
        );
        assert!(
            name.chars().count() <= 32,
            "tool name `{name}` exceeds 32 chars: a longer name needs a deliberate \
             review of the namespaced budget below, not just a new table row"
        );
        for prefix in ["mcp__memnoth__", "mcp_memnoth_", "memnoth_"] {
            assert!(
                prefix.len() + name.len() <= 63,
                "`{name}` under the `{prefix}` prefix exceeds 63 chars, the tightest \
                 documented host truncation budget"
            );
        }
    }
}

/// L2 — descriptions: tool and property descriptions present and within the
/// oldest documented unconditional cut. Extends the catalogue-only check in
/// `part_01` to the agent-utility family, the `kg_more` hatch and the
/// agent-session family.
#[test]
fn schema_lint_descriptions_nonempty_and_within_budget() {
    for tool in schema_lint_tools() {
        let name = tool["name"].as_str().unwrap();
        let description = tool["description"].as_str().unwrap_or_default();
        assert!(
            !description.trim().is_empty() && description.chars().count() <= 2048,
            "{name}: tool description is empty or over the 2048-char floor"
        );
        let properties = tool["inputSchema"]["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("{name}: inputSchema has no properties object"));
        for (key, prop) in properties {
            let prop_description = prop["description"].as_str().unwrap_or_default();
            assert!(
                !prop_description.trim().is_empty() && prop_description.chars().count() <= 2048,
                "{name}.{key}: property description is empty or over the 2048-char floor"
            );
        }
    }
}

/// L3 — instructions budget: the server playbook is injected into a host's
/// system prompt and silently cut by a host at a fixed length, so steering
/// past the cut simply does not exist for the model.
#[test]
fn schema_lint_instructions_within_hard_budget_over_target_floor_pinned() {
    let len = SERVER_INSTRUCTIONS.chars().count();
    assert!(
        len <= 4096,
        "SERVER_INSTRUCTIONS is {len} chars, over the current documented hard cut"
    );
    // KNOWN GAP (expected-failure): the 2048-char target is the older, still
    // shipped floor; the playbook exceeds it today. Trimming it to fit (the
    // inventory detail already lives in tool descriptions) must remove this
    // pin in the same change — and until then the pin also fails on growth.
    assert!(
        len > 2048,
        "SERVER_INSTRUCTIONS is {len} chars and now fits the 2048-char target: \
         remove the KNOWN GAP pin in this test"
    );
}

/// L4 — flat schemas only: root keys are the small allowed set, the root is
/// an object, `required` names real properties exactly once, and no
/// composition keyword appears at any depth of an input (or an output).
#[test]
fn schema_lint_flat_schemas_no_composition_keywords() {
    for tool in schema_lint_tools() {
        let name = tool["name"].as_str().unwrap();
        for (label, schema) in [
            ("inputSchema", &tool["inputSchema"]),
            ("outputSchema", &tool["outputSchema"]),
        ] {
            if label == "outputSchema" && schema.is_null() {
                continue;
            }
            let root = schema
                .as_object()
                .unwrap_or_else(|| panic!("{name}: {label} is not an object"));
            for key in root.keys() {
                assert!(
                    ALLOWED_ROOT_KEYS.contains(&key.as_str()),
                    "{name}: {label} root key `{key}` is outside the flat allowed set"
                );
            }
            assert_eq!(root["type"], json!("object"), "{name}: {label} root type");
            let mut hits = Vec::new();
            composition_hits(schema, label, &mut hits);
            assert!(
                hits.is_empty(),
                "{name}: {label} carries composition at {hits:?}"
            );
        }

        let schema = &tool["inputSchema"];
        let properties = schema["properties"].as_object().unwrap();
        let required = schema["required"]
            .as_array()
            .unwrap_or_else(|| panic!("{name}: required is not an array"));
        let mut seen = BTreeSet::new();
        for entry in required {
            let key = entry
                .as_str()
                .unwrap_or_else(|| panic!("{name}: required entry is not a string"));
            assert!(
                properties.contains_key(key),
                "{name}: required names unknown property `{key}`"
            );
            assert!(seen.insert(key), "{name}: required repeats `{key}`");
        }
    }

    // KNOWN GAP (expected-failure): `$schema` is stamped on typed outputs
    // (`output_object`) but on no input schema, so the dialect is declared on
    // one surface and implicit on the other. Stamping it on inputs too must
    // invert the first pin below; the output pin must keep holding.
    let tools = schema_lint_tools();
    let inputs_with_dollar_schema: Vec<String> = tools
        .iter()
        .filter(|tool| tool["inputSchema"].get("$schema").is_some())
        .map(|tool| tool["name"].as_str().unwrap().to_string())
        .collect();
    assert!(
        inputs_with_dollar_schema.is_empty(),
        "KNOWN GAP pin: inputs carrying $schema changed ({inputs_with_dollar_schema:?}) — \
         update the both-or-neither policy here"
    );
    let typed_with_dollar_schema: Vec<String> = tools
        .iter()
        .filter(|tool| {
            tool["outputSchema"]["$schema"] == json!("https://json-schema.org/draft/2020-12/schema")
        })
        .map(|tool| tool["name"].as_str().unwrap().to_string())
        .collect();
    let typed_declared: Vec<String> = tools
        .iter()
        .filter(|tool| !tool["outputSchema"].is_null())
        .map(|tool| tool["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        typed_with_dollar_schema, typed_declared,
        "every typed output stamps the same $schema dialect"
    );
}

/// L5 — no type-array unions in inputs: some hosts validate argument types
/// client-side and mishandle union types, so inputs keep scalar `type`
/// values. The one output-side union is allowlisted by exact path.
#[test]
fn schema_lint_no_type_array_unions_in_inputs() {
    let mut output_hits: Vec<(String, String)> = Vec::new();
    for tool in schema_lint_tools() {
        let name = tool["name"].as_str().unwrap().to_string();
        let mut hits = Vec::new();
        type_array_hits(&tool["inputSchema"], "inputSchema", &mut hits);
        assert!(
            hits.is_empty(),
            "{name}: input schema uses a type-array union at {hits:?}"
        );
        if !tool["outputSchema"].is_null() {
            let mut out_hits = Vec::new();
            type_array_hits(&tool["outputSchema"], "outputSchema", &mut out_hits);
            output_hits.extend(out_hits.into_iter().map(|path| (name.clone(), path)));
        }
    }
    assert_eq!(
        output_hits,
        vec![(
            "vault_invariants".to_string(),
            "outputSchema.properties.rows.items.properties.affected_count".to_string(),
        )],
        "the only output type-array union is the nullable counter, allowlisted by path"
    );
}

/// L6 — closed inputs and one contract across surfaces. The ideal is
/// `additionalProperties: false` on every input root (a boolean only: a
/// schema-valued form breaks narrow host converters) and byte-identical
/// input schemas on the capability-registry copies of ported tools.
#[test]
fn schema_lint_inputs_closed_or_pinned_open_and_registry_parity() {
    let tools = schema_lint_tools();
    let all_names = tool_names_of(&tools);
    let mut open: Vec<String> = Vec::new();
    let mut closed: Vec<String> = Vec::new();
    for tool in &tools {
        let name = tool["name"].as_str().unwrap().to_string();
        match tool["inputSchema"].get("additionalProperties") {
            None => open.push(name),
            Some(value) if *value == json!(false) => closed.push(name),
            Some(other) => panic!(
                "{name}: additionalProperties is {other}; when present it must be the \
                 boolean false, never true and never a schema"
            ),
        }
    }
    // KNOWN GAP (expected-failure): every input root is open today while the
    // capability-registry copies of the ported tools are already closed — two
    // answers to the same question. Flipping the builder to closed is a
    // total-surface decision: it must invert this pin (assert `closed` is
    // every tool and `open` is empty) in the same change, after the manifest
    // costs are re-measured for the larger payloads.
    assert_eq!(
        open, all_names,
        "KNOWN GAP pin: the set of tools with open inputs changed — if inputs were \
         closed deliberately, invert this pin instead of deleting it"
    );
    assert!(
        closed.is_empty(),
        "KNOWN GAP pin: closed inputs appeared ({closed:?}) — flip the builder totally \
         and invert the pin above"
    );

    // Registry parity: the contract-critical subset (property names, types,
    // required set) must already agree; whole-schema equality is pinned as
    // the known gap, since descriptions and closedness still diverge.
    let server_defs: BTreeMap<String, Value> = tools
        .iter()
        .map(|tool| {
            (
                tool["name"].as_str().unwrap().to_string(),
                tool["inputSchema"].clone(),
            )
        })
        .collect();
    let property_shape = |schema: &Value| -> BTreeMap<String, String> {
        schema["properties"]
            .as_object()
            .expect("inputSchema properties")
            .iter()
            .map(|(key, prop)| {
                (
                    key.clone(),
                    prop["type"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect()
    };
    let required_names = |schema: &Value| -> Vec<String> {
        schema["required"]
            .as_array()
            .map(|names| {
                names
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let registry = memnoth_capability::Registry::with_builtins();
    let mut deep_unequal: Vec<String> = Vec::new();
    for ported in registry.definitions(memnoth_capability::Profile::Full) {
        let name = ported["name"].as_str().unwrap();
        let Some(server_schema) = server_defs.get(name) else {
            continue;
        };
        assert_eq!(
            property_shape(server_schema),
            property_shape(&ported["inputSchema"]),
            "`{name}` declares different properties/types on the two surfaces"
        );
        assert_eq!(
            required_names(server_schema),
            required_names(&ported["inputSchema"]),
            "`{name}` requires different arguments on the two surfaces"
        );
        if *server_schema != ported["inputSchema"] {
            deep_unequal.push(name.to_string());
        }
    }
    deep_unequal.sort();
    // KNOWN GAP (expected-failure): converging the two surfaces (closed
    // inputs plus one description) empties this set; the pin makes that a
    // deliberate edit here rather than a silent drift the parity test in
    // `part_05` cannot see.
    assert_eq!(
        deep_unequal,
        vec![
            "fs_list".to_string(),
            "now".to_string(),
            "think".to_string()
        ],
        "KNOWN GAP pin: registry-vs-server input-schema divergence changed set"
    );
}

/// L7 — bare-object parameters: a property typed `object` with no declared
/// `properties` is invisible to a model in hosts that drop undeclared-object
/// parameters from the model-visible schema. Exactly two exist today.
#[test]
fn schema_lint_bare_object_params_are_allowlisted_exactly() {
    let tools = schema_lint_tools();
    let mut bare: Vec<(String, String)> = Vec::new();
    for tool in &tools {
        let name = tool["name"].as_str().unwrap();
        for (key, prop) in tool["inputSchema"]["properties"].as_object().unwrap() {
            if prop["type"] == json!("object") && prop.get("properties").is_none() {
                bare.push((name.to_string(), key.clone()));
            }
        }
    }
    bare.sort();
    // KNOWN GAP (expected-failure) for `receipt`: giving it declared
    // properties (the document sections its handler reads) removes that
    // entry. `kg_more.args` stays allowlisted by design — the inner
    // arguments are the reached tool's own and dynamic — with the host
    // limitation that a model in such a host cannot fill it; the direct
    // tools remain reachable in profiles whose set fits the cap.
    assert_eq!(
        bare,
        vec![
            ("evidence_receipt_verify".to_string(), "receipt".to_string()),
            ("kg_more".to_string(), "args".to_string()),
        ],
        "bare-object parameter set changed: declare properties, or allowlist \
         the new entry here with its host limitation stated"
    );

    // KNOWN GAP (expected-failure): the hatch's `tool` selector carries no
    // enum of the names it can reach, so a hallucinated name is only refused
    // at call time. Adding the enum of hidden names removes this pin.
    let kg_more = tools
        .iter()
        .find(|tool| tool["name"] == json!("kg_more"))
        .expect("kg_more is advertised where the code-graph family overflows");
    assert!(
        kg_more["inputSchema"]["properties"]["tool"]
            .get("enum")
            .is_none(),
        "KNOWN GAP pin: kg_more.tool gained an enum — remove this pin"
    );
}

/// L8 — honest annotations: all four hints present on every tool, read-only
/// never destructive, and the destructive set pinned by name so a new
/// closing/releasing verb forces a decision.
#[test]
fn schema_lint_annotations_present_and_destructive_set_pinned() {
    let mut destructive: Vec<String> = Vec::new();
    for tool in schema_lint_tools() {
        let name = tool["name"].as_str().unwrap();
        let annotations = &tool["annotations"];
        for hint in [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ] {
            assert!(
                annotations[hint].is_boolean(),
                "{name}: missing boolean annotation {hint}"
            );
        }
        if annotations["readOnlyHint"] == json!(true) {
            assert_eq!(
                annotations["destructiveHint"],
                json!(false),
                "{name}: read-only tools must never claim destructiveness"
            );
        }
        if annotations["destructiveHint"] == json!(true) {
            assert_eq!(
                annotations["readOnlyHint"],
                json!(false),
                "{name}: destructive tools are not read-only"
            );
            destructive.push(name.to_string());
        }
    }
    // The spec's own test for `false` is "only additive updates". Closing or
    // releasing environment state is not additive, so the closers and
    // releasers (`agent_session_close`, `coord_leave`, `coord_release`) are
    // pinned beside the vault closers. A new destructive tool must join this
    // set deliberately.
    assert_eq!(
        destructive,
        vec![
            "agent_session_close".to_string(),
            "context_correct".to_string(),
            "context_forget".to_string(),
            "context_supersede".to_string(),
            "coord_leave".to_string(),
            "coord_release".to_string(),
            "mem_forget".to_string(),
            "mem_ingest".to_string(),
            "mem_merge".to_string(),
            "mem_supersede".to_string(),
        ],
        "destructive set changed: a closing/releasing verb needs a deliberate \
         decision here"
    );
}

/// L9 — typed parity: a declared `outputSchema` and membership of the typed
/// set are the same fact, and no tool reachable only through the hatch may
/// become typed until the hatch forwards its structured result.
#[test]
fn schema_lint_typed_parity_and_hidden_kg_tools_untyped() {
    let tools = schema_lint_tools();
    let mut typed_present: Vec<String> = Vec::new();
    for tool in &tools {
        let name = tool["name"].as_str().unwrap();
        let declares = !tool["outputSchema"].is_null();
        assert_eq!(
            declares,
            declares_output_schema(name),
            "`{name}` declares an outputSchema but is not in the typed set, or the reverse"
        );
        if declares {
            typed_present.push(name.to_string());
        }
    }
    let mut typed_expected: Vec<String> = TYPED_OUTPUT_TOOLS
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    typed_expected.sort();
    assert_eq!(
        typed_present, typed_expected,
        "the typed set and the declared outputSchemas disagree"
    );

    let hidden = crate::visible::hidden_kg_tools(Profile::Full);
    assert_eq!(
        hidden.len(),
        9,
        "the hidden code-graph family changed size: {hidden:?}"
    );
    let catalogue = tool_definitions();
    for name in &hidden {
        let definition = catalogue
            .iter()
            .find(|tool| tool["name"] == json!(name))
            .unwrap_or_else(|| panic!("hidden tool `{name}` has no definition"));
        assert!(
            definition.get("outputSchema").is_none(),
            "hidden tool `{name}` became typed: the hatch would drop its \
             structured result until it forwards structuredContent"
        );
    }
}

/// L10 — published costs honest: `server.json` bytes are accounted against
/// a named projection. Today they measure the visible set, egress tools
/// included, which is larger than what a default host receives.
#[test]
fn schema_lint_published_cost_accounting_is_visible_not_advertised_pinned() {
    let published = manifest()["_meta"]["io.modelcontextprotocol.registry/publisher-provided"]
        ["toolSchemaCost"]["bytesPerProfile"]
        .clone();
    let published_map = published
        .as_object()
        .expect("server.json publishes per-profile schema costs");
    let published_bytes = |name: &str| {
        published_map
            .get(name)
            .and_then(Value::as_u64)
            .map(|n| n as usize)
    };

    let mut egress_profiles: Vec<String> = Vec::new();
    for (name, profile) in PROFILE_TABLE {
        // The explicit-egress mirror must match the real exposure gate.
        assert_eq!(
            advertised_with_web(*profile, crate::web::enabled()),
            crate::web::advertised_tools(*profile),
            "{name}: the web-off/on mirror drifted from the exposure gate"
        );
        let visible_bytes = schema_cost(*profile);
        let advertised_on = bytes_of(&advertised_with_web(*profile, true));
        assert_eq!(
            advertised_on, visible_bytes,
            "{name}: egress-on advertised bytes are not the visible bytes"
        );
        let advertised_off = bytes_of(&advertised_with_web(*profile, false));
        let has_egress = visible_tools(*profile)
            .iter()
            .any(|tool| crate::web::is_web_tool(tool["name"].as_str().unwrap_or_default()));
        if has_egress {
            egress_profiles.push((*name).to_string());
            // KNOWN GAP (expected-failure): the published figure names the
            // visible set, not the default advertised set a host actually
            // receives. Re-measuring the manifest from the advertised
            // projection (or renaming the field to say "visible") inverts
            // this branch: published == advertised_off, not visible.
            assert_eq!(
                published_bytes(name),
                Some(visible_bytes),
                "KNOWN GAP pin: {name} published cost changed projection"
            );
            assert!(
                published_bytes(name) != Some(advertised_off),
                "KNOWN GAP pin: {name} published cost now equals the advertised \
                 default — invert this pin to assert the honest measure"
            );
        } else {
            assert_eq!(
                published_bytes(name),
                Some(advertised_off),
                "{name}: with no egress tools, published cost must equal the \
                 advertised bytes exactly"
            );
        }
    }
    assert_eq!(
        egress_profiles,
        vec!["code".to_string(), "full".to_string()],
        "only code/full carry the egress tools whose cost the manifest misprices"
    );
}

/// L11 — pagination contract: `tools/list` returns one complete page and a
/// `cursor` parameter changes nothing. Pinning it makes real paging a
/// deliberate protocol change with a host re-test, not a silent edit.
#[test]
fn schema_lint_tools_list_cursor_returns_same_single_page() {
    let (e, c) = setup();
    for (_, profile) in PROFILE_TABLE {
        let base = handle_message_for_profile(
            &e,
            &c,
            *profile,
            rpc(1, "tools/list", json!({})),
            None,
            None,
        )
        .expect("tools/list answers");
        let cursored = handle_message_for_profile(
            &e,
            &c,
            *profile,
            rpc(2, "tools/list", json!({"cursor": "schema-lint-cursor"})),
            None,
            None,
        )
        .expect("tools/list with a cursor answers");
        assert_eq!(
            base["result"]["tools"], cursored["result"]["tools"],
            "{profile:?}: a cursor parameter changed the advertised set"
        );
        assert!(
            base["result"].get("nextCursor").is_none()
                && cursored["result"].get("nextCursor").is_none(),
            "{profile:?}: tools/list must stay single-page until paging is deliberate"
        );
    }
}

/// L12 — enum/parser agreement: every input enum is a non-empty set of
/// unique strings on a string property, the enum inventory is pinned, and
/// the one place where a description claims more than the enum admits is a
/// named gap.
#[test]
fn schema_lint_enums_wellformed_and_rerank_parser_gap_pinned() {
    let tools = schema_lint_tools();
    let mut enums: Vec<(String, String, Vec<String>)> = Vec::new();
    for tool in &tools {
        let name = tool["name"].as_str().unwrap();
        for (key, prop) in tool["inputSchema"]["properties"].as_object().unwrap() {
            let Some(values) = prop.get("enum") else {
                continue;
            };
            assert_eq!(
                prop["type"],
                json!("string"),
                "{name}.{key}: an enum on a non-string property needs a type-union, \
                 which L5 forbids in inputs"
            );
            let values: Vec<String> = values
                .as_array()
                .unwrap_or_else(|| panic!("{name}.{key}: enum is not an array"))
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .unwrap_or_else(|| panic!("{name}.{key}: enum value is not a string"))
                        .to_string()
                })
                .collect();
            let unique: BTreeSet<&String> = values.iter().collect();
            assert!(
                !values.is_empty() && unique.len() == values.len(),
                "{name}.{key}: enum is empty or repeats a value: {values:?}"
            );
            enums.push((name.to_string(), key.clone(), values));
        }
    }
    enums.sort();
    assert_eq!(
        enums,
        vec![
            (
                "context_pack".to_string(),
                "scope".to_string(),
                vec!["all".to_string(), "vault".to_string(), "code".to_string(),],
            ),
            (
                "context_search".to_string(),
                "scope".to_string(),
                vec!["all".to_string(), "vault".to_string(), "code".to_string(),],
            ),
            (
                "kg_why".to_string(),
                "direction".to_string(),
                vec!["down".to_string(), "up".to_string(), "both".to_string()],
            ),
            (
                "mem_search".to_string(),
                "rerank".to_string(),
                vec![
                    "off".to_string(),
                    "mmr".to_string(),
                    "cross_encoder".to_string(),
                    "llm".to_string(),
                ],
            ),
        ],
        "input enum inventory changed: a new enum, or a parser that accepts \
         values the schema does not list, needs a decision here"
    );

    // KNOWN GAP (expected-failure): the `mem_search.rerank` description
    // documents boolean compatibility the string enum cannot express, so a
    // host that validates arguments against the schema rejects a form the
    // parser accepts (the parser also keeps undocumented string aliases).
    // Removing the boolean sentence from the description — keeping the
    // leniency as undocumented compatibility — removes this pin. Widening
    // the type to a union is not the fix: L5 forbids it in inputs.
    let rerank = tools
        .iter()
        .find(|tool| tool["name"] == json!("mem_search"))
        .expect("mem_search is advertised")["inputSchema"]["properties"]["rerank"]
        .clone();
    assert_eq!(rerank["type"], json!("string"));
    assert!(
        rerank["description"]
            .as_str()
            .unwrap_or_default()
            .contains("A boolean is still accepted"),
        "KNOWN GAP pin: rerank description no longer claims boolean support — \
         remove this pin"
    );
}

/// Published meter definition: one admitted hosted call is the unit, and
/// every unmetered category stays at zero micros.
#[test]
fn schema_lint_published_meter_definition_invariants() {
    let meter =
        &manifest()["_meta"]["io.modelcontextprotocol.registry/publisher-provided"]["meter"];
    assert!(
        meter.is_object(),
        "server.json publishes no meter definition"
    );
    assert_eq!(meter["unit"], json!("hosted call"));
    assert_eq!(meter["microsPerAdmittedCall"], json!(200));
    for key in [
        "microsPerDeniedCall",
        "microsPerDiscoveryCall",
        "microsPerConsentCall",
        "microsPerRetryCall",
        "microsPerLocalCall",
    ] {
        assert_eq!(meter[key], json!(0), "{key} must be unmetered");
    }
    assert_eq!(meter["caps"], json!("customer-set"));
}
