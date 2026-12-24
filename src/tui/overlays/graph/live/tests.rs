use super::*;

const NOW: i64 = 1_800_000_000_000;

fn event(
    ts_ms: i64,
    client: Option<&str>,
    tool: &str,
    status: LiveStatus,
    latency_ms: u64,
) -> LiveEvent {
    LiveEvent {
        ts_ms,
        pid: 42,
        client: client.map(str::to_string),
        client_version: None,
        tool: tool.to_string(),
        args_keys: Vec::new(),
        args_bytes: 0,
        args_preview: None,
        status,
        latency_ms,
        receipt: None,
        error: None,
    }
}

fn journal_line(ts_ms: i64, client: Option<&str>, tool: &str) -> String {
    let client = match client {
        Some(name) => format!("\"{name}\""),
        None => "null".to_string(),
    };
    format!(
        "{{\"v\":1,\"ts_ms\":{ts_ms},\"pid\":7,\"client\":{client},\"client_version\":null,\
             \"tool\":\"{tool}\",\"args_keys\":[\"q\"],\"args_bytes\":9,\"args_preview\":null,\
             \"status\":\"ok\",\"latency_ms\":3,\"receipt\":\"rc_1\",\"error\":null}}"
    )
}

#[test]
fn a_valid_line_parses_every_field() {
    let line = "{\"v\":1,\"ts_ms\":1700000000000,\"pid\":99,\"client\":\"Claude\",\"client_version\":\"1.2.3\",\"tool\":\"mem_search\",\"args_keys\":[\"query\",\"limit\"],\"args_bytes\":42,\"args_preview\":null,\"status\":\"error\",\"latency_ms\":17,\"receipt\":\"rc_abc\",\"error\":\"boom\",\"future_field\":true}";
    let parsed = parse_line(line).expect("a schema line must parse");
    assert_eq!(parsed.ts_ms, 1_700_000_000_000);
    assert_eq!(parsed.pid, 99);
    assert_eq!(parsed.client.as_deref(), Some("Claude"));
    assert_eq!(parsed.client_version.as_deref(), Some("1.2.3"));
    assert_eq!(parsed.tool, "mem_search");
    assert_eq!(parsed.args_keys, ["query", "limit"]);
    assert_eq!(parsed.args_bytes, 42);
    assert_eq!(parsed.args_preview, None);
    assert_eq!(parsed.status, LiveStatus::Error);
    assert_eq!(parsed.latency_ms, 17);
    assert_eq!(parsed.receipt.as_deref(), Some("rc_abc"));
    assert_eq!(parsed.error.as_deref(), Some("boom"));
}

#[test]
fn malformed_future_and_mistyped_lines_are_skipped() {
    for line in [
        "not json at all",
        "",
        "[]",
        "{\"v\":2,\"ts_ms\":1,\"tool\":\"x\",\"status\":\"ok\"}",
        "{\"ts_ms\":1,\"tool\":\"x\",\"status\":\"ok\"}",
        "{\"v\":1,\"tool\":\"x\",\"status\":\"ok\"}",
        "{\"v\":1,\"ts_ms\":1,\"status\":\"ok\"}",
        "{\"v\":1,\"ts_ms\":1,\"tool\":\"x\",\"status\":\"pending\"}",
        "{\"v\":1,\"ts_ms\":\"soon\",\"tool\":\"x\",\"status\":\"ok\"}",
    ] {
        assert!(parse_line(line).is_none(), "must skip: {line}");
    }
    // Nullables may be absent entirely without losing the line.
    let sparse = parse_line("{\"v\":1,\"ts_ms\":5,\"tool\":\"now\",\"status\":\"ok\"}")
        .expect("required fields suffice");
    assert_eq!(sparse.client, None);
    assert_eq!(sparse.args_keys, Vec::<String>::new());
    assert_eq!(sparse.latency_ms, 0);
}

#[test]
fn statistics_count_the_window_and_age_against_the_given_now() {
    let events = vec![
        event(NOW - 1_000, Some("claude"), "a", LiveStatus::Ok, 10),
        event(NOW - 59_999, Some("cursor"), "b", LiveStatus::Error, 20),
        event(NOW - 60_000, Some("claude"), "c", LiveStatus::Ok, 30),
        event(NOW + 5_000, None, "d", LiveStatus::Error, 40),
    ];
    assert_eq!(events.len(), 4);
    assert_eq!(error_count(&events), 2);
    assert_eq!(avg_latency_ms(&events), 25.0);
    assert_eq!(avg_latency_ms(&[]), 0.0);
    assert_eq!(
        per_client_counts(&events),
        BTreeMap::from([("claude".to_string(), 2), ("cursor".to_string(), 1)])
    );
    assert_eq!(host_count(&events), 2);
    // 59_999ms old is inside the minute, 60_000ms old is not, and the
    // future-dated call counts as now.
    assert_eq!(requests_per_minute(&events, NOW), 3);
}

#[test]
fn the_sparkline_scales_twenty_three_second_buckets() {
    assert_eq!(sparkline(&[], NOW), "▁".repeat(20));
    let events = vec![
        event(NOW, Some("claude"), "a", LiveStatus::Ok, 1),
        event(NOW - 3_000, Some("claude"), "b", LiveStatus::Ok, 1),
        event(NOW - 3_000, Some("claude"), "c", LiveStatus::Ok, 1),
        event(NOW - 60_000, Some("claude"), "old", LiveStatus::Ok, 1),
    ];
    let line = sparkline(&events, NOW);
    assert_eq!(line.chars().count(), 20, "{line}");
    // Newest bucket holds 1 of a max of 2: ceil(1/2 * 7) = 4 -> '▅'.
    // The bucket 3s back holds the max -> '█'. The 60s-old call is out.
    assert!(line.ends_with("█▅"), "{line}");
    assert_eq!(line.matches('█').count(), 1, "{line}");
}

#[test]
fn clock_formatting_applies_the_given_offset() {
    assert_eq!(format_hms(0, 0), "00:00:00");
    assert_eq!(format_hms(86_399_000, 0), "23:59:59");
    assert_eq!(format_hms(0, 19_800), "05:30:00");
    assert_eq!(format_hms(-1_000, 0), "23:59:59");
    let row = row_text(
        &event(0, Some("claude"), "mem_search", LiveStatus::Error, 12),
        0,
    );
    assert_eq!(row, "00:00:00 ✗ claude mem_search 12ms ✗");
    let ok = row_text(&event(0, None, "now", LiveStatus::Ok, 0), 0);
    assert_eq!(ok, "00:00:00 ● — now 0ms ✓");
}

#[test]
fn detail_fields_gate_values_and_name_the_error() {
    let mut with_preview = event(0, Some("claude"), "t", LiveStatus::Error, 1);
    with_preview.args_preview = Some("{\"q\":\"hi\"}".to_string());
    with_preview.error = Some("nope".to_string());
    with_preview.receipt = Some("rc_1".to_string());

    let hidden = detail_fields(&with_preview, false);
    assert!(
        !hidden.iter().any(|(label, _)| *label == "Values"),
        "values stay out until v asks: {hidden:?}"
    );
    let shown = detail_fields(&with_preview, true);
    assert!(
        shown
            .iter()
            .any(|(label, value)| *label == "Values" && value == "{\"q\":\"hi\"}"),
        "{shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|(label, value)| *label == "Error" && value == "nope"),
        "{shown:?}"
    );

    let mut no_preview = event(0, Some("claude"), "t", LiveStatus::Ok, 1);
    no_preview.args_preview = None;
    let asked = detail_fields(&no_preview, true);
    assert!(
        asked
            .iter()
            .any(|(_, value)| value == "values hidden by server"),
        "a null preview after v must say the server hid it: {asked:?}"
    );
    assert!(
        !asked.iter().any(|(label, _)| *label == "Error"),
        "ok calls carry no error field: {asked:?}"
    );
}

#[test]
fn empty_messages_distinguish_no_journal_from_no_match() {
    assert_eq!(
        empty_message(0, None).as_deref(),
        Some("No MCP traffic yet — connect a host in the Hosts tab.")
    );
    assert_eq!(
        empty_message(3, Some("cursor")).as_deref(),
        Some("No traffic from cursor yet.")
    );
    assert_eq!(empty_message(3, None), None);
}

#[test]
fn the_reader_ingests_rotated_siblings_oldest_first_then_appends() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::write(
        root.join(ROTATED_FILE_2),
        format!("{}\n", journal_line(NOW - 30_000, Some("claude"), "oldest")),
    )
    .unwrap();
    std::fs::write(
        root.join(ROTATED_FILE_1),
        format!("{}\n", journal_line(NOW - 20_000, Some("claude"), "older")),
    )
    .unwrap();
    std::fs::write(
        root.join(JOURNAL_FILE),
        format!("{}\n", journal_line(NOW - 10_000, Some("claude"), "newest")),
    )
    .unwrap();

    let mut reader = JournalReader::new(root.to_path_buf());
    assert_eq!(reader.poll(), 3);
    let tools: Vec<&str> = reader.events().iter().map(|e| e.tool.as_str()).collect();
    assert_eq!(tools, ["oldest", "older", "newest"]);
    assert_eq!(reader.poll(), 0, "a second poll finds nothing new");

    // A half-written line waits for its newline.
    let current = root.join(JOURNAL_FILE);
    let mut text = std::fs::read_to_string(&current).unwrap();
    text.push_str(&journal_line(NOW, Some("claude"), "tail"));
    std::fs::write(&current, text).unwrap();
    assert_eq!(reader.poll(), 0, "an unterminated line is not consumed");
    let mut text = std::fs::read_to_string(&current).unwrap();
    text.push('\n');
    std::fs::write(&current, text).unwrap();
    assert_eq!(reader.poll(), 1);
    assert_eq!(reader.events().last().expect("tail").tool, "tail");
}

#[test]
fn the_reader_survives_rotation_without_replaying_the_siblings() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let first = journal_line(NOW - 2_000, Some("claude"), "first");
    let second = journal_line(NOW - 1_000, Some("claude"), "second");
    std::fs::write(root.join(JOURNAL_FILE), format!("{first}\n{second}\n")).unwrap();
    let mut reader = JournalReader::new(root.to_path_buf());
    assert_eq!(reader.poll(), 2);

    // The writer rotates by rename: current becomes .1, a fresh current
    // starts. The renamed bytes were already ingested, so the poll must
    // append only the genuinely new line.
    std::fs::rename(root.join(JOURNAL_FILE), root.join(ROTATED_FILE_1)).unwrap();
    std::fs::write(
        root.join(JOURNAL_FILE),
        format!("{}\n", journal_line(NOW, Some("claude"), "third")),
    )
    .unwrap();
    assert_eq!(reader.poll(), 1);
    let tools: Vec<&str> = reader.events().iter().map(|e| e.tool.as_str()).collect();
    assert_eq!(tools, ["first", "second", "third"]);
}

#[test]
fn the_reader_caps_the_retained_window_at_a_thousand() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let mut text = String::new();
    for index in 0..1_005 {
        text.push_str(&journal_line(
            NOW + i64::from(index),
            Some("claude"),
            &format!("tool-{index}"),
        ));
        text.push('\n');
    }
    std::fs::write(root.join(JOURNAL_FILE), text).unwrap();
    let mut reader = JournalReader::new(root.to_path_buf());
    assert_eq!(reader.poll(), 1_005);
    assert_eq!(reader.events().len(), MAX_RETAINED);
    assert_eq!(reader.events()[0].tool, "tool-5");
}

#[test]
fn scrolling_up_pauses_following_and_end_or_space_resumes() {
    let mut state = LiveState::from_events(vec![
        event(NOW - 2_000, Some("claude"), "a", LiveStatus::Ok, 1),
        event(NOW - 1_000, Some("claude"), "b", LiveStatus::Ok, 1),
        event(NOW, Some("claude"), "c", LiveStatus::Ok, 1),
    ]);
    assert!(state.is_following());
    assert_eq!(state.selected(), 2);

    state.move_by(-1);
    assert!(!state.is_following(), "above the newest pauses");
    assert_eq!(state.selected(), 1);
    state.move_by(1);
    assert!(
        !state.is_following(),
        "stepping back down does not resume by itself"
    );
    assert_eq!(state.selected(), 2);

    state.jump_end();
    assert!(state.is_following());
    state.toggle_pause();
    assert!(!state.is_following());
    assert_eq!(state.selected(), 2, "pausing leaves the selection put");
    state.toggle_pause();
    assert!(state.is_following());
    state.jump_home();
    assert_eq!(state.selected(), 0);
    assert!(!state.is_following());
    state.select(2);
    assert!(!state.is_following());
    assert_eq!(state.selected_event().expect("row c").tool, "c");
}

#[test]
fn following_rides_new_appends_only_while_unpaused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::write(
        root.join(JOURNAL_FILE),
        format!("{}\n", journal_line(NOW - 1_000, Some("claude"), "one")),
    )
    .unwrap();
    let mut state = LiveState::new(root.to_path_buf());
    assert_eq!(state.poll(), 1);
    assert_eq!(state.selected(), 0);

    let append = |text: &str| {
        let mut current = std::fs::read_to_string(root.join(JOURNAL_FILE)).unwrap();
        current.push_str(text);
        current.push('\n');
        std::fs::write(root.join(JOURNAL_FILE), current).unwrap();
    };
    append(&journal_line(NOW, Some("claude"), "two"));
    assert_eq!(state.poll(), 1);
    assert_eq!(state.selected(), 1, "following rides the newest append");

    state.move_by(-1);
    append(&journal_line(NOW + 1_000, Some("claude"), "three"));
    assert_eq!(state.poll(), 1);
    assert_eq!(state.selected(), 0, "paused selection does not drift");
    assert_eq!(state.selected_event().expect("row one").tool, "one");

    state.jump_end();
    assert_eq!(state.selected(), 2);
    assert!(state.is_following());
}

#[test]
fn the_client_filter_reclamps_and_cycles_through_the_chips() {
    let mut state = LiveState::from_events(vec![
        event(NOW - 2_000, Some("cursor"), "a", LiveStatus::Ok, 1),
        event(NOW - 1_000, Some("claude"), "b", LiveStatus::Ok, 1),
        event(NOW, Some("claude"), "c", LiveStatus::Ok, 1),
    ]);
    assert_eq!(
        state.chips(),
        vec![
            (None, 3),
            (Some("claude".to_string()), 2),
            (Some("cursor".to_string()), 1),
        ]
    );
    state.set_filter(Some("cursor".to_string()));
    assert_eq!(state.filtered_len(), 1);
    assert_eq!(state.selected(), 0);
    assert_eq!(state.selected_event().expect("cursor row").tool, "a");

    state.cycle_filter();
    assert_eq!(state.filter(), None, "after the last chip comes All");
    state.cycle_filter();
    assert_eq!(state.filter(), Some("claude"));
    assert_eq!(state.filtered_len(), 2);
    state.cycle_filter();
    assert_eq!(state.filter(), Some("cursor"));
    state.set_filter(Some("zed".to_string()));
    assert_eq!(state.filtered_len(), 0);
    assert_eq!(
        state.empty_message().as_deref(),
        Some("No traffic from zed yet.")
    );
}
