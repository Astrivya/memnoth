use super::*;

#[test]
fn prompts_only_offer_tools_the_server_can_run() {
    assert!(!prompt_available("handoff", Profile::Memory, false));
    assert!(!prompt_available("handoff", Profile::Code, false));
    assert!(prompt_available("handoff", Profile::Coord, false));
    assert!(prompt_available("handoff", Profile::Full, false));
    assert!(!prompt_available("ingest", Profile::Memory, true));
    assert!(prompt_available("ingest", Profile::Memory, false));
    assert!(prompt_available("recall", Profile::Memory, true));
    assert!(prompt_available("skill", Profile::Micro, true));
    assert!(!prompt_available("context_package", Profile::Memory, false));
    assert!(prompt_available("context_package", Profile::Code, true));
    assert!(!prompt_available("decision_review", Profile::Memory, false));
    assert!(prompt_available("decision_review", Profile::Coord, true));
    assert!(!prompt_available("maintenance", Profile::Code, false));
    assert!(prompt_available("maintenance", Profile::Full, true));
}

#[test]
fn prompts_and_tool_descriptions_only_name_tools_available_in_the_profile() {
    let known = all_known_tool_names();
    for profile in [
        Profile::Micro,
        Profile::Memory,
        Profile::Coord,
        Profile::Code,
        Profile::Full,
        Profile::Agent,
    ] {
        let reachable = reachable_tool_names(profile);
        for (label, text) in [
            ("instructions", server_instructions(profile)),
            ("guide", guide_markdown(profile)),
        ] {
            let missing = unavailable_tool_mentions(&text, &reachable, &known);
            assert!(
                missing.is_empty(),
                "{} {label} names unavailable tools: {missing:?}\n{text}",
                profile.name()
            );
        }
        for tool in crate::visible_tools(profile) {
            let name = tool["name"].as_str().unwrap_or("?");
            let description = tool["description"].as_str().unwrap_or_default();
            let missing = unavailable_tool_mentions(description, &reachable, &known);
            assert!(
                missing.is_empty(),
                "{} advertises {name} whose description names unavailable tools: {missing:?}\n{description}",
                profile.name()
            );
            if let Some(properties) = tool["inputSchema"]["properties"].as_object() {
                for (key, property) in properties {
                    let text = property["description"].as_str().unwrap_or_default();
                    let missing = unavailable_tool_mentions(text, &reachable, &known);
                    assert!(
                        missing.is_empty(),
                        "{} {name}.{key} description names unavailable tools: {missing:?}\n{text}",
                        profile.name()
                    );
                }
            }
        }
    }
}
