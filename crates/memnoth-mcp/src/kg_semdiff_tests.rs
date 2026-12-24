use super::*;

/// Registration half of the slice: the catalogue carries the tool
/// read-only and untyped (it is reachable only through `kg_more`, and
/// schema_lint L9 forbids a typed hidden tool until the hatch forwards
/// structured results), the registry knows the name, and the Full
/// profile reaches it by name through the hatch.
///
/// Membership lives in `memnoth_capability::TOOL_PROFILES`, outside this
/// slice's two files; the code-only row is
/// `("kg_semdiff", &[Profile::Code, Profile::Full])`, matching the other
/// code-graph verdicts. Narrow `code` therefore reaches it too.
#[test]
fn semdiff_tool_is_registered_read_only_and_listed_for_full() {
    let definition = tool_definitions()
        .into_iter()
        .find(|tool| tool["name"] == json!("kg_semdiff"))
        .expect("kg_semdiff is defined in the catalogue");
    assert_eq!(definition["annotations"]["readOnlyHint"], json!(true));
    assert_eq!(definition["annotations"]["destructiveHint"], json!(false));
    assert_eq!(definition["annotations"]["idempotentHint"], json!(true));
    assert!(
        definition.get("outputSchema").is_none(),
        "a hatch-only tool must not declare an outputSchema: {definition}"
    );
    assert!(!declares_output_schema("kg_semdiff"));

    assert!(
        is_registered_tool("kg_semdiff"),
        "the registry knows the name"
    );
    let full_hidden = crate::visible::kg_more_names(Profile::Full);
    assert!(
        full_hidden.iter().any(|name| name == "kg_semdiff"),
        "Full reaches kg_semdiff through kg_more: {full_hidden:?}"
    );
    // The `TOOL_PROFILES` row landed: `code` reaches it like the other
    // code-graph verdicts (through the hatch, since it is not a primary
    // `kg_*` name), so the old Full-only gap pin is gone.
    assert!(
        Profile::Code.allows("kg_semdiff"),
        "kg_semdiff must have a Code row in TOOL_PROFILES"
    );
    let code_hidden = crate::visible::kg_more_names(Profile::Code);
    assert!(
        code_hidden.iter().any(|name| name == "kg_semdiff"),
        "Code reaches kg_semdiff through kg_more: {code_hidden:?}"
    );
}

/// Dispatch half: until the bridge lands, a well-formed call answers
/// with the typed unsupported envelope naming the missing bridge, and
/// a malformed call still fails on its missing argument.
#[test]
fn semdiff_dispatch_names_the_missing_bridge() {
    let answer = kg_semdiff_call(&json!({"base": "v1", "head": "v2"}))
        .expect("a well-formed call answers, unsupported");
    assert_eq!(answer["tool"], json!("kg_semdiff"));
    assert_eq!(answer["supported"], json!(false));
    assert_eq!(answer["base_label"], json!("v1"));
    assert_eq!(answer["head_label"], json!("v2"));
    let reason = answer["reason"].as_str().unwrap_or_default();
    assert!(
        reason.contains("not available in server context"),
        "the reason names what is missing: {reason}"
    );
    assert!(
        reason.contains("Bridge needed"),
        "the reason names the next slice: {reason}"
    );
    assert!(
        answer["instead"]
            .as_str()
            .unwrap_or_default()
            .contains("kg semdiff"),
        "the nearest real answer is one step away: {answer}"
    );

    let error = kg_semdiff_call(&json!({"base": "v1"}))
        .expect_err("a missing head label is an error, not an empty diff");
    assert!(error.to_string().contains("head"), "{error}");
}
