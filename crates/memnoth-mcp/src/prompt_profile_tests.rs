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
