use super::*;

// Exact IDs are taken from Kind::default_model. These rows exercise receipt
// identity and rendering only; they make no claim about model capabilities.
struct IdentityFixture {
    provider: &'static str,
    model: &'static str,
    input: u64,
    output: u64,
    reasoning: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
}

const IDENTITY_FIXTURES: &[IdentityFixture] = &[
    IdentityFixture {
        provider: "anthropic",
        model: "claude-sonnet-4-5",
        input: 11,
        output: 4,
        reasoning: None,
        cache_read: Some(3),
        cache_write: Some(2),
    },
    IdentityFixture {
        provider: "openai",
        model: "gpt-4.1",
        input: 7,
        output: 2,
        reasoning: Some(1),
        cache_read: Some(5),
        cache_write: None,
    },
];

fn receipt() -> TurnReceipt {
    TurnReceipt {
        at_ms: 1,
        total_tokens: 12,
        prefix_hash: "hash".into(),
        layer_tokens: [3, 3, 3, 3],
        pieces: 4,
        input_tokens: 12_345,
        context_window_used: Some(10_000),
        context_window_model: Some("vendor/model:free".into()),
        context_window_provider: Some("gateway".into()),
        provider_id: Some("kilo".into()),
        reasoning_effort: Some("high".into()),
        duration_ms: Some(1_200),
        provider_requests: Some(2),
        tool_calls: Some(1),
        provider_reasoning_tokens: Some(23),
        provider_cache_read_tokens: Some(0),
        provider_cache_write_tokens: Some(18),
        provider_usage_reported: Some(true),
        provider_input_reported: Some(true),
        provider_output_reported: Some(true),
        output_tokens: 678,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        prompt: String::new(),
        cost_micros: Some(1_234),
        turn_id: Some(1),
    }
}

fn session_with(receipts: Vec<TurnReceipt>) -> Session {
    let mut session = Session::new("vendor/model:free");
    session.id = "usage-fixture".into();
    session.created_ms = 1;
    session.receipts = receipts;
    session
}

fn render_text(session: &Session) -> String {
    render(
        session,
        Some(100_000),
        "vendor/model:free",
        "gateway",
        Some("provider model catalog"),
        Some("medium"),
        false,
    )
}

fn receipt_for(provider: &str, model: &str) -> TurnReceipt {
    let mut row = receipt();
    row.provider_id = Some(provider.into());
    row.context_window_provider = Some(provider.into());
    row.context_window_model = Some(model.into());
    row.reasoning_effort = None;
    row
}

fn assert_text_json_parity(
    session: &Session,
    context: Option<u64>,
    configured_identity: Option<(&str, &str)>,
) -> serde_json::Value {
    let latest = session.receipts.last();
    let args = (
        context,
        configured_identity
            .map(|(model, _)| model)
            .or_else(|| latest.and_then(|row| row.context_window_model.as_deref()))
            .unwrap_or(""),
        configured_identity
            .map(|(_, provider)| provider)
            .or_else(|| latest.and_then(|row| row.context_window_provider.as_deref()))
            .unwrap_or(""),
        Some("explicit test configuration"),
        None,
    );
    let mut expected =
        serde_json::to_value(snapshot(session, args.0, args.1, args.2, args.3, args.4)).unwrap();
    let mut actual: serde_json::Value = serde_json::from_str(&render(
        session, args.0, args.1, args.2, args.3, args.4, true,
    ))
    .unwrap();
    actual.as_object_mut().unwrap().remove("session_age_ms");
    expected.as_object_mut().unwrap().remove("session_age_ms");
    let text = render(session, args.0, args.1, args.2, args.3, args.4, false);
    for row in &session.receipts {
        if let (Some(provider), Some(model)) = (
            row.provider_id.as_deref(),
            row.context_window_model.as_deref(),
        ) {
            assert!(text.contains(&format!("{provider} · {model}")), "{text}");
        }
    }
    assert_eq!(actual, expected);
    actual
}

#[test]
fn exact_id_fixtures_render_receipt_usage_and_context_identity_consistently() {
    for fixture in IDENTITY_FIXTURES {
        let mut row = receipt_for(fixture.provider, fixture.model);
        row.input_tokens = fixture.input;
        row.output_tokens = fixture.output;
        row.context_window_used = Some(fixture.input);
        row.provider_reasoning_tokens = fixture.reasoning;
        row.provider_cache_read_tokens = fixture.cache_read;
        row.provider_cache_write_tokens = fixture.cache_write;
        let session = session_with(vec![row]);
        let value = assert_text_json_parity(&session, None, None);
        assert_eq!(value["latest_turn"]["provider"], fixture.provider);
        assert_eq!(value["latest_turn"]["model"], fixture.model);
        assert!(value["latest_turn"]["effort"].is_null());
        assert_eq!(value["context_window"]["model"], fixture.model);
        assert_eq!(value["context_window"]["provider"], fixture.provider);
        assert_eq!(value["input_tokens"]["value"], fixture.input);
        assert_eq!(value["output_tokens"]["value"], fixture.output);
        assert_eq!(
            value["reasoning_output_tokens"]["value"],
            serde_json::json!(fixture.reasoning)
        );
        assert_eq!(
            value["cache_read_tokens"]["value"],
            serde_json::json!(fixture.cache_read)
        );
        assert_eq!(
            value["cache_write_tokens"]["value"],
            serde_json::json!(fixture.cache_write)
        );
        assert_eq!(value["context_window"]["occupancy_tokens"], fixture.input);
        assert!(value["context_window"]["limit_tokens"].is_null());
    }
}

#[test]
fn reset_boundary_uses_only_latest_exact_model_context_and_effort() {
    let mut first = receipt_for("openai", "gpt-4.1");
    first.context_window_used = Some(8_000);
    first.reasoning_effort = Some("high".into());
    let mut second = receipt_for("anthropic", "claude-sonnet-4-5");
    second.turn_id = Some(2);
    second.context_window_used = None;
    second.reasoning_effort = None;

    let session = session_with(vec![first, second]);
    let value = assert_text_json_parity(&session, Some(200_000), Some(("gpt-4.1", "openai")));
    assert_eq!(value["latest_turn"]["model"], "claude-sonnet-4-5");
    assert!(value["latest_turn"]["effort"].is_null());
    assert_eq!(value["next_turn_effort"], "provider default");
    assert_eq!(value["context_window"]["model"], "claude-sonnet-4-5");
    assert!(value["context_window"]["occupancy_tokens"].is_null());
    assert!(value["context_window"]["limit_tokens"].is_null());
}

#[test]
fn legacy_receipt_keeps_missing_identity_effort_and_categories_unknown() {
    let legacy = serde_json::json!({
        "at_ms": 1,
        "total_tokens": 12,
        "prefix_hash": "legacy",
        "layer_tokens": [3, 3, 3, 3],
        "pieces": 4,
        "input_tokens": 0,
        "output_tokens": 0,
        "cache_read_tokens": 0,
        "cache_write_tokens": 0
    });
    let row: TurnReceipt = serde_json::from_value(legacy).unwrap();
    let value = assert_text_json_parity(&session_with(vec![row]), None, None);
    assert!(value["latest_turn"]["provider"].is_null());
    assert!(value["latest_turn"]["model"].is_null());
    assert!(value["latest_turn"]["effort"].is_null());
    for category in [
        "input_tokens",
        "output_tokens",
        "reasoning_output_tokens",
        "cache_read_tokens",
        "cache_write_tokens",
    ] {
        assert_eq!(value["latest_turn"][category]["status"], "not reported");
        assert!(value["latest_turn"][category]["value"].is_null());
    }
}

#[test]
fn partial_categories_and_reported_zero_have_text_json_parity() {
    let mut zero = receipt_for("openai", "gpt-4.1");
    zero.input_tokens = 0;
    zero.provider_input_reported = Some(true);
    zero.provider_output_reported = Some(false);
    zero.provider_reasoning_tokens = None;
    zero.provider_cache_read_tokens = Some(0);
    zero.provider_cache_write_tokens = None;

    let mut partial = receipt_for("openai", "gpt-4.1");
    partial.turn_id = Some(2);
    partial.provider_input_reported = Some(false);
    partial.provider_output_reported = Some(true);
    partial.provider_reasoning_tokens = Some(0);
    partial.provider_cache_read_tokens = None;
    partial.provider_cache_write_tokens = Some(7);

    let value = assert_text_json_parity(&session_with(vec![zero, partial]), None, None);
    for (field, expected, coverage) in [
        ("input_tokens", 0, 1),
        ("output_tokens", 678, 1),
        ("reasoning_output_tokens", 0, 1),
        ("cache_read_tokens", 0, 1),
        ("cache_write_tokens", 7, 1),
    ] {
        assert_eq!(value[field]["status"], "partially reported", "{field}");
        assert_eq!(value[field]["value"], expected, "{field}");
        assert_eq!(value[field]["reported_turns"], coverage, "{field}");
    }
}

#[test]
fn text_includes_exact_identity_effort_usage_activity_latency_and_source() {
    let text = render_text(&session_with(vec![receipt()]));
    for expected in [
        "active  gateway · vendor/model:free",
        "kilo · vendor/model:free",
        "effort high",
        "latest completed turn",
        "turn 1 · kilo · vendor/model:free · effort high",
        "turn requests       2",
        "turn tools          1",
        "12,345",
        "reasoning output",
        "cache read",
        "cache write",
        "provider requests",
        "tool calls",
        "turn latency  avg 1.2s",
        "output throughput",
        "provider model catalog",
        "90,000 remaining",
        "~$0.001234 estimate",
        "not provider-billed cost",
    ] {
        assert!(text.contains(expected), "missing {expected:?}: {text}");
    }
    assert!(text.contains("cache read          0 tokens"), "{text}");
}

#[test]
fn provider_reported_zero_is_distinct_from_missing_categories() {
    let mut row = receipt();
    row.provider_cache_read_tokens = Some(0);
    row.provider_cache_write_tokens = None;
    let text = render_text(&session_with(vec![row]));
    assert!(text.contains("cache read          0 tokens"), "{text}");
    assert!(text.contains("cache write         not reported"), "{text}");

    let mut unknown = receipt();
    unknown.provider_cache_read_tokens = None;
    unknown.provider_usage_reported = Some(false);
    unknown.provider_input_reported = Some(false);
    unknown.provider_output_reported = Some(false);
    unknown.input_tokens = 0;
    unknown.output_tokens = 0;
    let text = render_text(&session_with(vec![unknown]));
    assert!(text.contains("input               not reported"), "{text}");
    assert!(text.contains("cache read          not reported"), "{text}");
}

#[test]
fn json_has_the_same_known_values_and_explicit_unknown_statuses() {
    let json_text = render(
        &session_with(vec![receipt()]),
        Some(100_000),
        "vendor/model:free",
        "gateway",
        Some("provider model catalog"),
        Some("medium"),
        true,
    );
    let value: serde_json::Value = serde_json::from_str(&json_text).unwrap();
    assert_eq!(value["provider_requests"]["value"], 2);
    assert_eq!(value["tool_calls"]["value"], 1);
    assert_eq!(value["latest_turn"]["provider_requests"]["value"], 2);
    assert_eq!(value["latest_turn"]["tool_calls"]["value"], 1);
    assert_eq!(value["latest_turn"]["latency_ms"]["value"], 1_200);
    assert_eq!(value["active_provider"], "gateway");
    assert_eq!(value["active_model"], "vendor/model:free");
    assert_eq!(value["reasoning_output_tokens"]["value"], 23);
    assert_eq!(value["cache_read_tokens"]["value"], 0);
    assert_eq!(value["context_window"]["remaining_tokens"], 90_000);
    assert!(value["context_window"]["over_limit_tokens"].is_null());
    assert_eq!(value["cost"]["status"], "estimate");
    assert_eq!(value["rate_limits"]["status"], "not reported");
    assert_eq!(
        value["context_window"]["limit_source"],
        "provider model catalog"
    );

    let mut unknown = receipt();
    unknown.provider_usage_reported = Some(false);
    unknown.provider_input_reported = Some(false);
    unknown.provider_output_reported = Some(false);
    unknown.provider_cache_read_tokens = None;
    unknown.input_tokens = 0;
    unknown.output_tokens = 0;
    let value: serde_json::Value = serde_json::from_str(&render(
        &session_with(vec![unknown]),
        None,
        "vendor/model:free",
        "gateway",
        None,
        None,
        true,
    ))
    .unwrap();
    assert_eq!(value["input_tokens"]["status"], "not reported");
    assert_eq!(value["input_tokens"]["value"], serde_json::Value::Null);
    assert_eq!(value["cache_read_tokens"]["status"], "not reported");
}

#[test]
fn partial_category_reports_keep_unknown_zero_and_positive_values_distinct() {
    let mut input_only = receipt();
    input_only.input_tokens = 0;
    input_only.provider_input_reported = Some(true);
    input_only.provider_output_reported = Some(false);
    input_only.provider_reasoning_tokens = None;
    input_only.provider_cache_read_tokens = Some(0);
    input_only.provider_cache_write_tokens = None;

    let mut output_only = receipt();
    output_only.provider_input_reported = Some(false);
    output_only.provider_output_reported = Some(true);
    output_only.provider_reasoning_tokens = Some(0);
    output_only.provider_cache_read_tokens = None;
    output_only.provider_cache_write_tokens = Some(7);

    let session = session_with(vec![input_only, output_only]);
    let value: serde_json::Value = serde_json::from_str(&render(
        &session,
        Some(100_000),
        "vendor/model:free",
        "gateway",
        Some("provider model catalog"),
        None,
        true,
    ))
    .unwrap();

    for (field, expected_status, expected_value, expected_coverage) in [
        ("input_tokens", "partially reported", 0, 1),
        ("output_tokens", "partially reported", 678, 1),
        ("reasoning_output_tokens", "partially reported", 0, 1),
        ("cache_read_tokens", "partially reported", 0, 1),
        ("cache_write_tokens", "partially reported", 7, 1),
    ] {
        assert_eq!(value[field]["status"], expected_status, "{field}");
        assert_eq!(value[field]["value"], expected_value, "{field}");
        assert_eq!(value[field]["reported_turns"], expected_coverage, "{field}");
    }

    let mut none = receipt();
    none.provider_input_reported = Some(false);
    none.provider_output_reported = Some(false);
    none.provider_reasoning_tokens = None;
    none.provider_cache_read_tokens = None;
    none.provider_cache_write_tokens = None;
    let unknown: serde_json::Value = serde_json::from_str(&render(
        &session_with(vec![none]),
        None,
        "vendor/model:free",
        "gateway",
        None,
        None,
        true,
    ))
    .unwrap();
    for field in [
        "input_tokens",
        "output_tokens",
        "reasoning_output_tokens",
        "cache_read_tokens",
        "cache_write_tokens",
    ] {
        assert_eq!(unknown[field]["status"], "not reported", "{field}");
        assert!(unknown[field]["value"].is_null(), "{field}");
    }
}

#[test]
fn provider_only_switch_does_not_reuse_the_previous_providers_context_limit() {
    let mut direct = receipt();
    direct.provider_id = Some("openai".into());
    direct.context_window_provider = Some("openai".into());
    direct.context_window_model = Some("shared-model-id".into());
    direct.context_window_used = Some(8_000);

    let mut gateway = direct.clone();
    gateway.provider_id = Some("kilo".into());
    gateway.context_window_provider = Some("kilo".into());
    gateway.context_window_used = Some(9_000);

    let value: serde_json::Value = serde_json::from_str(&render(
        &session_with(vec![direct, gateway]),
        Some(128_000),
        "shared-model-id",
        "openai",
        Some("OpenAI catalog"),
        None,
        true,
    ))
    .unwrap();
    assert_eq!(value["context_window"]["provider"], "kilo");
    assert_eq!(value["context_window"]["model"], "shared-model-id");
    assert_eq!(value["context_window"]["occupancy_tokens"], 9_000);
    assert!(value["context_window"]["limit_tokens"].is_null());
    assert!(value["context_window"]["limit_source"].is_null());
    assert!(value["context_window"]["remaining_tokens"].is_null());
}

#[test]
fn latest_effort_reset_does_not_inherit_the_previous_turn_effort() {
    let mut explicit = receipt();
    explicit.reasoning_effort = Some("high".into());
    let mut default = receipt();
    default.turn_id = Some(2);
    default.reasoning_effort = None;

    let session = session_with(vec![explicit, default]);
    let json: serde_json::Value = serde_json::from_str(&render(
        &session,
        Some(100_000),
        "vendor/model:free",
        "gateway",
        Some("provider model catalog"),
        None,
        true,
    ))
    .unwrap();
    assert!(json["latest_turn"]["effort"].is_null());
    assert_eq!(json["next_turn_effort"], "provider default");
    assert_eq!(json["models"][0]["efforts"], serde_json::json!(["high"]));

    let text = render(
        &session,
        Some(100_000),
        "vendor/model:free",
        "gateway",
        Some("provider model catalog"),
        None,
        false,
    );
    assert!(text.contains("turn 2 · kilo · vendor/model:free · effort not recorded"));
    assert!(text.contains("next turn effort  provider default"));
}

#[test]
fn text_and_json_are_rendered_from_the_same_semantic_snapshot() {
    let session = session_with(vec![receipt()]);
    let mut expected = serde_json::to_value(snapshot(
        &session,
        Some(100_000),
        "vendor/model:free",
        "gateway",
        Some("provider model catalog"),
        Some("medium"),
    ))
    .unwrap();
    let mut actual: serde_json::Value = serde_json::from_str(&render(
        &session,
        Some(100_000),
        "vendor/model:free",
        "gateway",
        Some("provider model catalog"),
        Some("medium"),
        true,
    ))
    .unwrap();

    // Session age is sampled when each rendering is created, so the two
    // snapshots can legitimately differ by a few milliseconds. Compare
    // every stable semantic field and validate the sampled age separately.
    let actual_age = actual["session_age_ms"].as_u64().unwrap();
    let expected_age = expected["session_age_ms"].as_u64().unwrap();
    assert!(actual_age > 0);
    assert!(expected_age > 0);
    actual.as_object_mut().unwrap().remove("session_age_ms");
    expected.as_object_mut().unwrap().remove("session_age_ms");
    assert_eq!(actual, expected);

    let text = render_text(&session);
    for semantic in [
        expected["active_provider"].as_str().unwrap(),
        expected["active_model"].as_str().unwrap(),
        expected["next_turn_effort"].as_str().unwrap(),
        expected["context_window"]["limit_source"].as_str().unwrap(),
        expected["cost"]["status"].as_str().unwrap(),
    ] {
        assert!(text.contains(semantic), "missing {semantic:?}: {text}");
    }
    assert!(text.contains("12,345 tokens"), "{text}");
    assert!(text.contains("90,000 remaining"), "{text}");
    assert!(text.contains("~$0.001234 estimate"), "{text}");
    assert!(text.contains("not provider-billed cost"), "{text}");
}

#[test]
fn context_limit_is_not_reused_for_a_different_model_or_provider() {
    let text = render(
        &session_with(vec![receipt()]),
        Some(100_000),
        "other/model",
        "gateway",
        Some("provider model catalog"),
        None,
        false,
    );
    assert!(
        text.contains("10,000 tokens · model limit unavailable"),
        "{text}"
    );
    assert!(!text.contains("/ 100,000 tokens"), "{text}");
}

#[test]
fn context_overflow_reports_zero_remaining_and_the_overage_without_underflow() {
    let mut row = receipt();
    row.context_window_used = Some(100_050);
    let text = render_text(&session_with(vec![row.clone()]));
    assert!(text.contains("0 remaining · 50 over"), "{text}");

    let value: serde_json::Value = serde_json::from_str(&render(
        &session_with(vec![row]),
        Some(100_000),
        "vendor/model:free",
        "gateway",
        Some("provider model catalog"),
        Some("medium"),
        true,
    ))
    .unwrap();
    assert_eq!(value["context_window"]["remaining_tokens"], 0);
    assert_eq!(value["context_window"]["over_limit_tokens"], 50);
}

#[test]
fn empty_session_reports_unknown_metrics_without_fabricated_zero_cost() {
    let text = render_text(&session_with(Vec::new()));
    assert!(text.contains("input               not reported"), "{text}");
    assert!(text.contains("provider requests   not reported"), "{text}");
    assert!(text.contains("turn latency  not recorded"), "{text}");
    assert!(
        text.contains("not available · local model/config price table"),
        "{text}"
    );
    assert!(!text.contains("$0.000000"), "{text}");
}

#[test]
fn model_rows_group_exact_provider_and_model_pairs() {
    let first = receipt();
    let mut second = receipt();
    second.provider_id = Some("openai".into());
    second.context_window_model = Some("gpt-exact-2026-01".into());
    let value: serde_json::Value = serde_json::from_str(&render(
        &session_with(vec![first, second]),
        None,
        "",
        "",
        None,
        None,
        true,
    ))
    .unwrap();
    assert_eq!(value["models"].as_array().unwrap().len(), 2);
}

// ---- Fixture-driven acceptance matrix (P22-103) -----------------------
//
// Every scenario below carries one semantic expectation. The text and JSON
// renderings are both checked against it: JSON is compared to the snapshot
// that text also renders from, and the fixture states the substrings that
// must (or must not) appear in the text form.

use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct Fixture {
    case: String,
    scenarios: Vec<Scenario>,
}

#[derive(Debug, Deserialize)]
struct Scenario {
    name: String,
    render: FixtureRender,
    receipts: Vec<TurnReceipt>,
    expect: FixtureExpect,
}

#[derive(Debug, Deserialize)]
struct FixtureRender {
    context_window_size: Option<u64>,
    context_model: String,
    context_provider: String,
    context_window_source: Option<String>,
    next_turn_effort: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FixtureExpect {
    json: serde_json::Value,
    #[serde(default)]
    text_contains: Vec<String>,
    #[serde(default)]
    text_not_contains: Vec<String>,
    #[serde(default)]
    models_len: Option<usize>,
}

fn json_path<'a>(value: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    let mut current = value;
    for part in path.split('.') {
        current = match part.parse::<usize>() {
            Ok(index) => current.get(index)?,
            Err(_) => current.get(part)?,
        };
    }
    Some(current)
}

fn check_scenario(case: &str, scenario: &Scenario) {
    let mut session = Session::new(scenario.render.context_model.as_str());
    session.id = "usage-fixture".into();
    session.created_ms = 1;
    session.receipts = scenario.receipts.clone();

    let render_args = &scenario.render;
    let args = (
        render_args.context_window_size,
        render_args.context_model.as_str(),
        render_args.context_provider.as_str(),
        render_args.context_window_source.as_deref(),
        render_args.next_turn_effort.as_deref(),
    );
    let text = render(&session, args.0, args.1, args.2, args.3, args.4, false);
    let json_text = render(&session, args.0, args.1, args.2, args.3, args.4, true);

    let mut actual: serde_json::Value = serde_json::from_str(&json_text).unwrap_or_else(|error| {
        panic!(
            "{case}/{}: invalid JSON ({error}): {json_text}",
            scenario.name
        )
    });
    let mut expected_snapshot =
        serde_json::to_value(snapshot(&session, args.0, args.1, args.2, args.3, args.4)).unwrap();

    // Session age is sampled per rendering; it is the only field allowed to
    // differ between the two calls. Everything else must be identical.
    actual.as_object_mut().unwrap().remove("session_age_ms");
    expected_snapshot
        .as_object_mut()
        .unwrap()
        .remove("session_age_ms");
    assert_eq!(
        actual, expected_snapshot,
        "{case}/{}: text and JSON must come from one snapshot",
        scenario.name
    );

    for (path, expected) in scenario.expect.json.as_object().unwrap() {
        let observed = json_path(&actual, path)
            .unwrap_or_else(|| panic!("{case}/{}: missing JSON path {path}", scenario.name));
        assert_eq!(observed, expected, "{case}/{}: {path}", scenario.name);
    }
    if let Some(expected_len) = scenario.expect.models_len {
        assert_eq!(
            actual["models"].as_array().unwrap().len(),
            expected_len,
            "{case}/{}: exact provider/model groups",
            scenario.name
        );
    }
    for needle in &scenario.expect.text_contains {
        assert!(
            text.contains(needle),
            "{case}/{}: missing {needle:?} in text: {text}",
            scenario.name
        );
    }
    for needle in &scenario.expect.text_not_contains {
        assert!(
            !text.contains(needle),
            "{case}/{}: unexpected {needle:?} in text: {text}",
            scenario.name
        );
    }
}

fn check_fixture(raw: &str) {
    let fixture: Fixture = serde_json::from_str(raw).expect("fixture must parse");
    assert!(!fixture.scenarios.is_empty(), "fixture has no scenarios");
    for scenario in &fixture.scenarios {
        check_scenario(&fixture.case, scenario);
    }
}

#[test]
fn boundary_01_provider_model_switch() {
    check_fixture(include_str!(
        "../../../../tests/fixtures/usage_boundary_01_provider_model_switch.json"
    ));
}

#[test]
fn boundary_02_provider_only_mismatch() {
    check_fixture(include_str!(
        "../../../../tests/fixtures/usage_boundary_02_provider_only_mismatch.json"
    ));
}

#[test]
fn boundary_03_override_reset() {
    check_fixture(include_str!(
        "../../../../tests/fixtures/usage_boundary_03_override_reset.json"
    ));
}

#[test]
fn boundary_04_effort_reset() {
    check_fixture(include_str!(
        "../../../../tests/fixtures/usage_boundary_04_effort_reset.json"
    ));
}

#[test]
fn boundary_05_partial_categories() {
    check_fixture(include_str!(
        "../../../../tests/fixtures/usage_boundary_05_partial_categories.json"
    ));
}

#[test]
fn boundary_06_missing_usage_and_legacy_receipt() {
    check_fixture(include_str!(
        "../../../../tests/fixtures/usage_boundary_06_missing_usage_legacy.json"
    ));
}

#[test]
fn boundary_07_context_occupancy() {
    check_fixture(include_str!(
        "../../../../tests/fixtures/usage_boundary_07_context_occupancy.json"
    ));
}

#[test]
fn boundary_08_interrupted_turn() {
    check_fixture(include_str!(
        "../../../../tests/fixtures/usage_boundary_08_interrupted_turn.json"
    ));
}

#[test]
fn boundary_09_multiple_requests_per_turn() {
    check_fixture(include_str!(
        "../../../../tests/fixtures/usage_boundary_09_multiple_requests_per_turn.json"
    ));
}

#[test]
fn boundary_10_cost_coverage() {
    check_fixture(include_str!(
        "../../../../tests/fixtures/usage_boundary_10_cost_coverage.json"
    ));
}

#[test]
fn preset_receipt_identities_are_recognized_and_stay_distinct() {
    for preset in [
        "opencode-console",
        "opencode-go",
        "command-code",
        "mistral",
        "kilo",
    ] {
        assert!(is_recognized(preset), "{preset} must be recognized");
        assert_eq!(provider_label(Some(preset)).as_deref(), Some(preset));
        assert_eq!(provider_recognition(Some(preset)), "recognized");
    }
    assert_ne!(
        provider_label(Some("opencode-console")),
        provider_label(Some("opencode-go"))
    );
    assert_eq!(
        provider_recognition(Some("unknown-gateway")),
        "unrecognized"
    );
    assert_eq!(
        provider_label(Some("unknown-gateway")).as_deref(),
        Some("unknown/other")
    );
    // Legacy Console spellings on old receipts resolve to the preset.
    for alias in ["zen", "opencode-zen", "ZEN"] {
        assert!(is_recognized(alias), "{alias} must be recognized");
        assert_eq!(provider_recognition(Some(alias)), "recognized");
        assert_eq!(provider_label(Some(alias)).as_deref(), Some(alias));
    }
}
