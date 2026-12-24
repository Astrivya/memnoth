use super::*;

#[test]
fn a_receipt_round_trips_and_is_priced() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::new("m");
    session.user("hi");
    session.record_receipt(TurnReceipt {
        at_ms: 1_000,
        total_tokens: 120,
        prefix_hash: "7e1ce76298c3ac7e".into(),
        layer_tokens: [10, 20, 30, 60],
        pieces: 3,
        input_tokens: 100,
        context_window_used: Some(100),
        context_window_model: Some("m".into()),
        context_window_provider: Some("provider".into()),
        provider_id: Some("openai".into()),
        reasoning_effort: Some("high".into()),
        duration_ms: Some(1_200),
        provider_requests: Some(2),
        tool_calls: Some(1),
        provider_reasoning_tokens: Some(4),
        provider_cache_read_tokens: Some(0),
        provider_cache_write_tokens: Some(3),
        provider_usage_reported: Some(true),
        provider_input_reported: Some(true),
        provider_output_reported: Some(true),
        output_tokens: 20,
        cache_read_tokens: 80,
        cache_write_tokens: 5,
        prompt: "you are a helpful assistant\n\nwhat is 2+2".into(),
        cost_micros: Some(42),
        turn_id: None,
    });
    let path = session.save(dir.path()).unwrap();
    let back = Session::load(&path).unwrap();
    assert_eq!(back.receipts, session.receipts);
    assert_eq!(
        back.last_receipt().map(|r| r.prefix_hash.as_str()),
        Some("7e1ce76298c3ac7e")
    );
    assert_eq!(back.spend(), (42, 1));
    assert_eq!(
        (back.input_tokens, back.output_tokens),
        (100, 20),
        "a resumed session keeps the token totals its receipts recorded"
    );
}

fn write(path: &str, before: &str, after: &str) -> WriteReceipt {
    WriteReceipt {
        at_ms: 1_000,
        path: path.into(),
        before: before.into(),
        after: after.into(),
        turn_id: None,
    }
}

#[test]
fn a_write_receipt_round_trips_with_both_sides_exact() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::new("m");
    session.user("edit it");
    // CRLF and no final newline: the two things a renderer normalises away, and therefore the
    // two things a revert rebuilt from rendered lines would lose.
    let receipt = write("src/a.rs", "one\r\ntwo", "one\r\n2\r\nthree");
    session.record_write(receipt.clone());
    let path = session.save(dir.path()).unwrap();
    let back = Session::load(&path).unwrap();
    assert_eq!(back.writes, vec![receipt]);
    assert_eq!(back.writes[0].before, "one\r\ntwo");
    assert_eq!(back.writes[0].after, "one\r\n2\r\nthree");
}

#[test]
fn a_file_written_before_writes_existed_loads_with_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v2.jsonl");
    std::fs::write(
        &path,
        "{\"version\":2,\"id\":\"old\",\"model\":\"m\",\"created_ms\":1}\n\
             {\"role\":\"user\",\"content\":\"hi\",\"at_ms\":1}\n\
             {\"at_ms\":2,\"total_tokens\":10,\"prefix_hash\":\"0\",\"layer_tokens\":[0,0,0,10],\
             \"pieces\":1,\"input_tokens\":5,\"output_tokens\":5,\"cache_read_tokens\":0,\
             \"cache_write_tokens\":0}\n",
    )
    .unwrap();
    let session = Session::load(&path).unwrap();
    assert_eq!(session.messages.len(), 1);
    assert_eq!(session.receipts.len(), 1, "v2 rows still classify");
    assert!(session.writes.is_empty());
}

#[test]
fn a_newer_format_is_refused_by_name_not_as_a_parse_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("future.jsonl");
    let future = FORMAT_VERSION + 1;
    std::fs::write(
        &path,
        format!("{{\"version\":{future},\"id\":\"f\",\"model\":\"m\",\"created_ms\":1}}\n"),
    )
    .unwrap();
    let error = format!("{:#}", Session::load(&path).unwrap_err());
    assert!(error.contains("newer memnoth"), "{error}");
    assert!(error.contains(&format!("format {future}")), "{error}");
}

#[test]
fn an_unpriced_receipt_is_not_counted_as_free() {
    let mut session = Session::new("m");
    session.record_receipt(TurnReceipt {
        at_ms: 1,
        total_tokens: 10,
        prefix_hash: "0".into(),
        layer_tokens: [0, 0, 0, 10],
        pieces: 1,
        input_tokens: 5,
        context_window_used: None,
        context_window_model: None,
        context_window_provider: None,
        provider_id: None,
        reasoning_effort: None,
        duration_ms: None,
        provider_requests: None,
        tool_calls: None,
        provider_reasoning_tokens: None,
        provider_cache_read_tokens: None,
        provider_cache_write_tokens: None,
        provider_usage_reported: None,
        provider_input_reported: None,
        provider_output_reported: None,
        output_tokens: 5,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        prompt: String::new(),
        cost_micros: None,
        turn_id: None,
    });
    assert_eq!(session.spend(), (0, 0));
}

#[test]
fn a_file_written_before_receipts_existed_still_loads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.jsonl");
    std::fs::write(
        &path,
        "{\"version\":1,\"id\":\"old\",\"model\":\"m\",\"created_ms\":1}\n\
             {\"role\":\"user\",\"content\":\"hi\",\"at_ms\":1}\n",
    )
    .unwrap();
    let session = Session::load(&path).unwrap();
    assert_eq!(session.messages.len(), 1);
    assert!(session.receipts.is_empty());
    assert!(session.last_receipt().is_none());
}

#[test]
fn a_session_round_trips_through_disk() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new("claude-sonnet-4");
    s.user("why is refresh failing");
    s.assistant("because the lease is cached");
    s.account(120, 34);
    let path = s.save(dir.path()).unwrap();
    assert!(path.exists());

    let back = Session::load(&path).unwrap();
    assert_eq!(back.id, s.id);
    assert_eq!(back.model, "claude-sonnet-4");
    assert_eq!(back.messages.len(), 2);
    assert_eq!(back.messages[0].role, Role::User);
    assert_eq!(back.messages[1].content, "because the lease is cached");
}

#[test]
fn saving_twice_replaces_the_file_instead_of_appending_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new("m");
    s.user("one");
    let path = s.save(dir.path()).unwrap();
    s.user("two");
    s.save(dir.path()).unwrap();
    let back = Session::load(&path).unwrap();
    assert_eq!(back.messages.len(), 2);
}

#[test]
fn an_empty_file_is_an_error_not_an_empty_session() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.jsonl");
    fs::write(&path, "").unwrap();
    let err = Session::load(&path).unwrap_err();
    assert!(format!("{err:#}").contains("empty"), "{err:#}");
}

#[test]
fn ids_sort_by_creation() {
    let a = Session::new("m");
    std::thread::sleep(std::time::Duration::from_millis(2));
    let b = Session::new("m");
    assert!(b.id > a.id, "{} should sort after {}", b.id, a.id);
}

#[test]
fn generated_session_ids_are_unique_across_rapid_generations() {
    use std::collections::HashSet;
    // No sleeping between creations: rapid ids often share a millisecond
    // and always share a pid, the two inputs the old format relied on.
    let ids: HashSet<String> = (0..1_000).map(|_| Session::new("m").id).collect();
    assert_eq!(ids.len(), 1_000);
}

#[test]
fn generated_session_ids_at_the_same_millisecond_are_unique() {
    use std::collections::HashSet;
    let ids: HashSet<String> = (0..1_000)
        .map(|_| new_session_id(1_700_000_000_000))
        .collect();
    assert_eq!(ids.len(), 1_000);
    assert!(
        ids.iter().all(|id| id.starts_with("1700000000000-")),
        "the timestamp prefix is kept even when the suffix carries the uniqueness"
    );
}

#[test]
fn generated_session_id_keeps_the_sortable_prefix_and_filename_safe_shape() {
    let session = Session::new("m");
    let (prefix, suffix) = session
        .id
        .split_once('-')
        .unwrap_or_else(|| panic!("id has no timestamp separator: {}", session.id));
    assert_eq!(
        prefix.parse::<i64>(),
        Ok(session.created_ms),
        "the prefix is the creation millisecond, so ids still sort by creation"
    );
    assert_eq!(suffix.len(), 32, "128 bits rendered as hex");
    assert!(
        suffix
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
        "the suffix is lowercase hex, not a pid: {suffix}"
    );
    assert!(
        session.id.len() <= 64,
        "an id must stay inside the session-name length limit: {}",
        session.id.len()
    );
    assert!(
        session
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'),
        "an id becomes a filename and must be filename-safe: {}",
        session.id
    );
}

#[test]
fn stamping_gives_each_turn_the_instant_it_was_asked() {
    let mut s = Session::new("m");
    s.user("first");
    s.assistant("one");
    s.user("second");
    s.stamp_turns(&[1_000, 2_000]);
    assert_eq!(s.messages[0].at_ms, 1_000);
    assert_eq!(s.messages[2].at_ms, 2_000);
    // Fewer times than turns leaves the rest at the save time rather than at zero.
    let mut short = Session::new("m");
    short.user("a");
    short.user("b");
    short.stamp_turns(&[7]);
    assert_eq!(short.messages[0].at_ms, 7);
    assert_ne!(short.messages[1].at_ms, 0);
}

#[test]
fn turns_are_the_user_messages_and_rewind_keeps_the_prompt() {
    let mut s = Session::new("m");
    s.user("first");
    s.assistant("one");
    s.user("second");
    s.assistant("two");
    assert_eq!(s.turns(), vec![0, 2]);

    assert!(s.rewind_to_turn(1));
    assert_eq!(s.messages.len(), 3, "the second prompt survives");
    assert_eq!(s.messages[2].content, "second");
}

fn receipt(at_ms: i64, cost_micros: Option<u64>) -> TurnReceipt {
    TurnReceipt {
        at_ms,
        total_tokens: 10,
        prefix_hash: "0000000000000000".into(),
        layer_tokens: [0, 0, 0, 10],
        pieces: 1,
        input_tokens: 5,
        context_window_used: None,
        context_window_model: None,
        context_window_provider: None,
        provider_id: None,
        reasoning_effort: None,
        duration_ms: None,
        provider_requests: None,
        tool_calls: None,
        provider_reasoning_tokens: None,
        provider_cache_read_tokens: None,
        provider_cache_write_tokens: None,
        provider_usage_reported: None,
        provider_input_reported: None,
        provider_output_reported: None,
        output_tokens: 5,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        prompt: String::new(),
        cost_micros,
        turn_id: None,
    }
}

#[test]
fn a_rewind_drops_the_receipts_after_the_cut() {
    let mut s = Session::new("m");
    s.user("first");
    s.assistant("one");
    s.user("second");
    s.assistant("two");
    s.record_receipt(receipt(1, Some(10)));
    s.record_receipt(receipt(2, Some(30)));
    assert_eq!(s.spend(), (40, 2));

    assert!(s.rewind_to_turn(1));
    assert_eq!(
        s.receipts.len(),
        1,
        "the fork must not carry the spend of a turn it cut"
    );
    assert_eq!(s.spend(), (10, 1));
}

#[test]
fn a_rewind_to_the_last_turn_has_nothing_to_cut() {
    let mut s = Session::new("m");
    s.user("only");
    s.assistant("answer");
    s.user("pasted again");
    assert!(!s.rewind_to_turn(1), "the prompt is the last row");
    assert!(!s.rewind_to_turn(9), "out of range is false, not a panic");
}

#[test]
fn a_cut_before_a_turn_drops_its_prompt_and_everything_after() {
    let mut s = Session::new("m");
    s.user("first");
    s.assistant("one");
    s.user("second");
    s.assistant("two");
    s.user("third");
    s.assistant("three");
    s.record_receipt(receipt(1, Some(10)));
    s.record_receipt(receipt(2, Some(20)));
    s.record_receipt(receipt(3, Some(30)));
    s.add_checkpoint(0, "turn 0".into());
    s.add_checkpoint(1, "turn 1".into());
    s.add_checkpoint(2, "turn 2".into());
    s.record_approval(ApprovalRecord::user("edit_file", "a.rs", true, "me").at_turn(0));
    s.record_approval(ApprovalRecord::user("edit_file", "b.rs", true, "me").at_turn(1));

    assert!(s.cut_before_turn(1));

    let texts: Vec<&str> = s.messages.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(texts, vec!["first", "one"], "the edited prompt goes too");
    assert_eq!(s.receipts.len(), 1, "no spend for answers that are gone");
    assert_eq!(s.checkpoints.len(), 1);
    assert_eq!(s.approvals.len(), 1);
    assert_eq!(s.approvals[0].subject, "a.rs");
}

#[test]
fn a_cut_before_the_first_turn_empties_the_conversation() {
    let mut s = Session::new("m");
    s.user("only");
    s.assistant("answer");
    assert!(s.cut_before_turn(0));
    assert!(s.messages.is_empty());
    assert!(!s.cut_before_turn(0), "nothing left to cut");
    assert!(!s.cut_before_turn(9), "out of range is false, not a panic");
}

#[test]
fn a_fork_is_a_new_id_over_the_same_conversation() {
    let mut s = Session::new("m");
    s.user("first");
    s.assistant("one");
    let forked = s.fork("t1");
    assert_ne!(forked.id, s.id);
    assert!(forked.id.ends_with("-fork-t1"));
    assert_eq!(forked.messages, s.messages);
}

#[test]
fn a_rewound_fork_saves_under_its_own_name_and_leaves_the_original_alone() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new("m");
    s.user("first");
    s.assistant("one");
    s.user("second");
    s.assistant("two");
    let original = s.save(dir.path()).unwrap();

    let mut forked = s.fork("t2");
    assert!(forked.rewind_to_turn(1));
    let branch = forked.save(dir.path()).unwrap();

    assert_ne!(original, branch);
    assert_eq!(Session::load(&original).unwrap().messages.len(), 4);
    assert_eq!(Session::load(&branch).unwrap().messages.len(), 3);
}

#[test]
fn checkpoints_are_created_at_turn_boundaries() {
    let mut s = Session::new("m");
    s.user("first");
    s.assistant("one");

    // Add a checkpoint after turn 0
    s.add_checkpoint(0, "turn 0".to_string());
    assert_eq!(s.checkpoints.len(), 1);
    assert_eq!(s.checkpoints[0].turn_id, 0);
    assert_eq!(s.checkpoints[0].label, "turn 0");

    s.user("second");
    s.assistant("two");

    // Add a checkpoint after turn 1
    s.add_checkpoint(1, "turn 1".to_string());
    assert_eq!(s.checkpoints.len(), 2);
    assert_eq!(s.checkpoints[1].turn_id, 1);
    assert_eq!(s.checkpoints[1].label, "turn 1");
}

#[test]
fn a_write_receipt_includes_turn_id() {
    let mut s = Session::new("m");
    s.user("edit it");

    let receipt = WriteReceipt {
        at_ms: 1_000,
        path: "src/a.rs".into(),
        before: "one\n".into(),
        after: "two\n".into(),
        turn_id: Some(0),
    };
    s.record_write(receipt.clone());

    assert_eq!(s.writes.len(), 1);
    assert_eq!(s.writes[0].turn_id, Some(0));
    assert_eq!(s.writes[0].path, "src/a.rs");
    assert_eq!(s.writes[0].before, "one\n");
    assert_eq!(s.writes[0].after, "two\n");
}

#[test]
fn a_rewind_truncates_writes_and_checkpoints() {
    let mut s = Session::new("m");
    s.user("first");
    s.assistant("one");
    s.user("second");
    s.assistant("two");

    // Add checkpoint after turn 0
    s.add_checkpoint(0, "turn 0".to_string());

    // Add a write receipt for turn 0
    let write_0 = WriteReceipt {
        at_ms: 1_000,
        path: "src/a.rs".into(),
        before: "one\n".into(),
        after: "two\n".into(),
        turn_id: Some(0),
    };
    s.record_write(write_0);

    // Add a write receipt for turn 1
    let write_1 = WriteReceipt {
        at_ms: 2_000,
        path: "src/b.rs".into(),
        before: "three\n".into(),
        after: "four\n".into(),
        turn_id: Some(1),
    };
    s.record_write(write_1);

    assert_eq!(s.writes.len(), 2);
    assert_eq!(s.checkpoints.len(), 1);

    // Rewind to turn 0 (keep turn 0, cut turn 1)
    assert!(s.rewind_to_turn(0));

    // Should keep only writes from turn 0
    assert_eq!(s.writes.len(), 1);
    assert_eq!(s.writes[0].turn_id, Some(0));

    // Should truncate checkpoints
    assert_eq!(s.checkpoints.len(), 0);
}

#[test]
fn checkpoints_round_trip_through_disk() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new("m");
    s.user("first");
    s.assistant("one");
    s.add_checkpoint(0, "turn 0".to_string());
    s.user("second");
    s.assistant("two");
    s.add_checkpoint(1, "turn 1".to_string());

    let path = s.save(dir.path()).unwrap();
    let back = Session::load(&path).unwrap();

    assert_eq!(back.checkpoints.len(), 2);
    assert_eq!(back.checkpoints[0].turn_id, 0);
    assert_eq!(back.checkpoints[0].label, "turn 0");
    assert_eq!(back.checkpoints[1].turn_id, 1);
    assert_eq!(back.checkpoints[1].label, "turn 1");
}

#[test]
fn write_receipts_with_turn_id_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new("m");
    s.user("edit it");

    let receipt = WriteReceipt {
        at_ms: 1_000,
        path: "src/a.rs".into(),
        before: "one\n".into(),
        after: "two\n".into(),
        turn_id: Some(0),
    };
    s.record_write(receipt.clone());

    let path = s.save(dir.path()).unwrap();
    let back = Session::load(&path).unwrap();

    assert_eq!(back.writes.len(), 1);
    assert_eq!(back.writes[0].turn_id, Some(0));
    assert_eq!(back.writes[0].path, "src/a.rs");
    assert_eq!(back.writes[0].before, "one\n");
    assert_eq!(back.writes[0].after, "two\n");
}

#[test]
fn a_delegated_fleet_round_trips_with_its_spend() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::new("m");
    session.subagents.push(SubagentRecord {
        record: SubagentRecord::KIND.to_string(),
        agent_id: "run-1".into(),
        parent_id: None,
        root_id: None,
        session_id: Some("payments".into()),
        role: "sentinel".into(),
        task: "audit auth".into(),
        status: "done".into(),
        spawn_seq: 1,
        depth: 1,
        model: Some("m".into()),
        worktree: None,
        unread: true,
        remote: true,
        activity: vec!["returned: no findings".into()],
        usage: Some(SubagentUsageRecord {
            tokens: 2_100,
            usd: 0.004,
            turns: 2,
            tool_calls: 3,
            estimated: false,
        }),
        started_ms: Some(1_000),
        finished_ms: Some(2_000),
        current: None,
    });

    let path = session.save(dir.path()).unwrap();
    let back = Session::load(&path).unwrap();

    assert_eq!(back.subagents.len(), 1);
    assert_eq!(back.subagents[0].role, "sentinel");
    assert_eq!(back.subagents[0].status, "done");
    assert_eq!(back.subagents[0].usage.unwrap().tokens, 2_100);
    assert_eq!(back.messages.len(), 0, "a subagent row is not a message");
}

fn loss_row(record_id: &str, seq: usize, prev_hash: Option<&str>) -> CompactionLossRow {
    CompactionLossRow::new(serde_json::json!({
        "schema": "mn-compaction-loss/1",
        "record_id": record_id,
        "seq_in_session": seq,
        "prev_hash": prev_hash,
        "session_id": "sess-1",
        "counts": { "summarised": 1, "dropped": 0 },
    }))
}

#[test]
fn compaction_loss_rows_round_trip_with_their_chain_across_save_and_reload() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::new("m");
    session.user("first");
    session.assistant("one");
    let first = loss_row("id-a", 0, None);
    let second = loss_row("id-b", 1, Some("id-a"));
    session.append_loss_record(first.clone());
    session.append_loss_record(second.clone());
    assert_eq!(
        session.compaction_losses(),
        &[first.clone(), second.clone()]
    );

    let path = session.save(dir.path()).unwrap();
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(raw.contains("\"version\":7"), "{raw}");
    assert!(
        raw.contains("\"record\":\"compaction_loss\""),
        "the rows carry their discriminator: {raw}"
    );

    let back = Session::load(&path).unwrap();
    assert_eq!(back.compaction_losses(), &[first, second]);
    assert_eq!(back.messages.len(), 2, "a loss row is not a message");
    let losses = back.compaction_losses();
    assert_eq!(losses[0].seq_in_session(), Some(0));
    assert_eq!(losses[0].prev_hash(), None);
    assert_eq!(losses[0].record_id(), Some("id-a"));
    assert_eq!(losses[1].seq_in_session(), Some(1));
    assert_eq!(
        losses[1].prev_hash(),
        Some("id-a"),
        "the chain link survives the reload"
    );
    assert_eq!(losses[1].record_id(), Some("id-b"));
    assert_eq!(
        losses[1].loss["counts"]["summarised"],
        serde_json::json!(1),
        "the payload is carried verbatim, nested fields included"
    );
}

#[test]
fn a_file_written_before_compaction_loss_rows_existed_loads_with_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v6.jsonl");
    std::fs::write(
        &path,
        "{\"version\":6,\"id\":\"old\",\"model\":\"m\",\"created_ms\":1}\n\
             {\"role\":\"user\",\"content\":\"hi\",\"at_ms\":1}\n\
             {\"at_ms\":2,\"total_tokens\":10,\"prefix_hash\":\"0\",\"layer_tokens\":[0,0,0,10],\
             \"pieces\":1,\"input_tokens\":5,\"output_tokens\":5,\"cache_read_tokens\":0,\
             \"cache_write_tokens\":0}\n",
    )
    .unwrap();
    let session = Session::load(&path).unwrap();
    assert_eq!(session.messages.len(), 1);
    assert_eq!(session.receipts.len(), 1, "v6 rows still classify");
    assert!(
        session.compaction_losses().is_empty(),
        "no loss rows before v7, and none are invented"
    );
    assert!(load_loss_records(&path).unwrap().is_empty());
}

#[test]
fn load_loss_records_reads_the_rows_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::new("m");
    session.user("hi");
    session.append_loss_record(loss_row("id-a", 0, None));

    let path = session.save(dir.path()).unwrap();
    let rows = load_loss_records(&path).unwrap();
    assert_eq!(rows, session.compaction_losses());
    assert_eq!(rows[0].record, CompactionLossRow::KIND);
}

#[test]
fn a_compaction_loss_line_without_an_object_payload_is_malformed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad-loss.jsonl");
    std::fs::write(
        &path,
        "{\"version\":7,\"id\":\"s\",\"model\":\"m\",\"created_ms\":1}\n\
             {\"record\":\"compaction_loss\",\"loss\":\"not a record\"}\n",
    )
    .unwrap();
    let error = format!("{:#}", Session::load(&path).unwrap_err());
    assert!(error.contains("compaction loss"), "{error}");
}

const HEADER_LINE: &str = "{\"version\":7,\"id\":\"s1\",\"model\":\"m\",\"created_ms\":1}\n";

fn session_file(dir: &tempfile::TempDir, name: &str, contents: &str) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, contents).unwrap();
    path
}

#[test]
fn tolerant_load_recovers_the_prefix_before_a_torn_last_line() {
    let dir = tempfile::tempdir().unwrap();
    let path = session_file(
        &dir,
        "torn-tail.jsonl",
        &format!(
            "{HEADER_LINE}\
                 {{\"role\":\"user\",\"content\":\"hello\",\"at_ms\":1}}\n\
                 {{\"role\":\"assistant\",\"content\":\"hi\",\"at_ms\":2}}\n\
                 {{\"role\":\"user\",\"content\":\"hel"
        ),
    );

    assert!(
        Session::load(&path).is_err(),
        "the strict load still refuses the whole file"
    );

    let (session, report) = Session::load_tolerant(&path).unwrap();
    assert_eq!(session.messages.len(), 2);
    assert_eq!(session.messages[1].content, "hi");
    assert_eq!(report.recovered_turns, 1);
    assert_eq!(report.dropped_tail_lines, 1);
    assert_eq!(report.first_error_line, Some(4));
    assert!(!report.is_clean());
}

#[test]
fn tolerant_load_stops_at_a_torn_middle_line_and_keeps_only_the_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let path = session_file(
        &dir,
        "torn-middle.jsonl",
        &format!(
            "{HEADER_LINE}\
                 {{\"role\":\"user\",\"content\":\"first\",\"at_ms\":1}}\n\
                 {{\"role\":\"assistant\",\"content\":\"ans\n\
                 {{\"role\":\"assistant\",\"content\":\"one\",\"at_ms\":2}}\n\
                 {{\"role\":\"user\",\"content\":\"second\",\"at_ms\":3}}\n\
                 {{\"role\":\"assistant\",\"content\":\"two\",\"at_ms\":4}}\n"
        ),
    );

    let (session, report) = Session::load_tolerant(&path).unwrap();
    assert_eq!(
        session.messages.len(),
        1,
        "later lines are dropped even though they would parse: the prefix is all that is known good"
    );
    assert_eq!(session.messages[0].content, "first");
    assert_eq!(report.recovered_turns, 1);
    assert_eq!(
        report.dropped_tail_lines, 4,
        "the torn line and everything after it"
    );
    assert_eq!(report.first_error_line, Some(3));
}

#[test]
fn tolerant_load_refuses_an_empty_file_like_the_strict_load() {
    let dir = tempfile::tempdir().unwrap();
    let path = session_file(&dir, "empty.jsonl", "");

    let err = Session::load_tolerant(&path).unwrap_err();
    assert!(format!("{err:#}").contains("empty"), "{err:#}");
}

#[test]
fn tolerant_load_of_an_all_valid_file_reports_no_drops() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::new("m");
    session.user("first");
    session.assistant("one");
    session.user("second");
    session.assistant("two");
    session.record_receipt(receipt(1, Some(10)));
    let path = session.save(dir.path()).unwrap();

    let (loaded, report) = Session::load_tolerant(&path).unwrap();
    assert_eq!(loaded.messages, session.messages);
    assert_eq!(loaded.receipts, session.receipts);
    assert_eq!(report.recovered_turns, 2);
    assert_eq!(report.dropped_tail_lines, 0);
    assert_eq!(report.first_error_line, None);
    assert!(report.is_clean());
    assert_eq!(
        loaded.messages.len(),
        Session::load(&path).unwrap().messages.len(),
        "a clean tolerant load agrees with the strict one"
    );
}

#[test]
fn tolerant_load_recovers_the_prefix_before_json_truncated_at_eof() {
    let dir = tempfile::tempdir().unwrap();
    let path = session_file(
        &dir,
        "truncated.jsonl",
        &format!(
            "{HEADER_LINE}\
                 {{\"role\":\"user\",\"content\":\"hello\",\"at_ms\":1}}\n\
                 {{\"role\":\"assistant\",\"content\":\"hi\",\"at_ms\":2}}\n\
                 {{\"role\":\"user\",\"content\":\"a question cut off mid-str"
        ),
    );

    let (session, report) = Session::load_tolerant(&path).unwrap();
    assert_eq!(session.messages.len(), 2);
    assert_eq!(report.recovered_turns, 1);
    assert_eq!(report.dropped_tail_lines, 1);
    assert_eq!(report.first_error_line, Some(4));
}

#[test]
fn tolerant_load_stops_at_a_well_formed_line_with_the_wrong_shape() {
    let dir = tempfile::tempdir().unwrap();
    // Valid JSON, but a message with neither `content` nor `at_ms`: the
    // typed parse fails where the syntax parse succeeds, and stopping
    // there is the same rule as for a torn line.
    let path = session_file(
        &dir,
        "wrong-shape.jsonl",
        &format!(
            "{HEADER_LINE}\
                 {{\"role\":\"user\",\"content\":\"first\",\"at_ms\":1}}\n\
                 {{\"role\":\"user\"}}\n\
                 {{\"role\":\"assistant\",\"content\":\"one\",\"at_ms\":2}}\n"
        ),
    );

    let (session, report) = Session::load_tolerant(&path).unwrap();
    assert_eq!(session.messages.len(), 1);
    assert_eq!(report.recovered_turns, 1);
    assert_eq!(report.dropped_tail_lines, 2);
    assert_eq!(report.first_error_line, Some(3));
}

#[test]
fn tolerant_load_ignores_blank_lines_but_counts_them_in_line_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let path = session_file(
        &dir,
        "blanks.jsonl",
        &format!(
            "{HEADER_LINE}\
                 {{\"role\":\"user\",\"content\":\"first\",\"at_ms\":1}}\n\
                 \n\
                 not json\n\
                 {{\"role\":\"assistant\",\"content\":\"one\",\"at_ms\":2}}\n"
        ),
    );

    let (session, report) = Session::load_tolerant(&path).unwrap();
    assert_eq!(session.messages.len(), 1);
    assert_eq!(report.recovered_turns, 1);
    assert_eq!(
        report.dropped_tail_lines, 2,
        "the blank line is not a dropped line"
    );
    assert_eq!(
        report.first_error_line,
        Some(4),
        "line 3 is blank, so the bad line is physical line 4"
    );
}

#[test]
fn tolerant_load_still_refuses_a_bad_header_and_a_newer_format() {
    let dir = tempfile::tempdir().unwrap();

    let bad_header = session_file(&dir, "bad-header.jsonl", "not a header\n");
    let err = Session::load_tolerant(&bad_header).unwrap_err();
    assert!(
        format!("{err:#}").contains("session header is not valid JSON"),
        "{err:#}"
    );

    let future = FORMAT_VERSION + 1;
    let newer = session_file(
        &dir,
        "newer.jsonl",
        &format!("{{\"version\":{future},\"id\":\"f\",\"model\":\"m\",\"created_ms\":1}}\n"),
    );
    let err = Session::load_tolerant(&newer).unwrap_err();
    assert!(format!("{err:#}").contains("newer memnoth"), "{err:#}");
}

fn header(incognito: bool) -> Header {
    Header {
        version: FORMAT_VERSION,
        id: "s1".into(),
        model: "m".into(),
        created_ms: 1,
        project_id: None,
        incognito,
    }
}

#[test]
fn a_new_session_is_not_incognito_and_the_header_omits_the_default() {
    let session = Session::new("m");
    assert!(!session.incognito);
    assert!(!session.is_incognito());

    // `false` is the default, so it is not written at all: a normal
    // session file stays byte-for-byte what it was before the field
    // existed, and reading it back still yields `false`.
    let text = serde_json::to_string(&header(false)).unwrap();
    assert!(!text.contains("incognito"), "{text}");
    let back: Header = serde_json::from_str(&text).unwrap();
    assert!(!back.incognito);
}

#[test]
fn an_incognito_header_round_trips_as_true() {
    let text = serde_json::to_string(&header(true)).unwrap();
    assert!(text.contains("\"incognito\":true"), "{text}");
    let back: Header = serde_json::from_str(&text).unwrap();
    assert!(back.incognito);
}

#[test]
fn incognito_constructors_mark_the_session_and_a_fork_keeps_the_mark() {
    let via_new = Session::new_incognito("m");
    assert!(via_new.incognito);
    assert!(via_new.is_incognito());

    let via_builder = Session::new("m").with_incognito(true);
    assert!(via_builder.is_incognito());

    let from_rows =
        Session::from_rows("rows-id", "m", [(Role::User, "hi".to_string())]).with_incognito(true);
    assert!(from_rows.is_incognito());

    // Clearing is a construction-time choice, not a live toggle: the
    // builder takes the value it is given.
    assert!(
        !Session::new_incognito("m")
            .with_incognito(false)
            .is_incognito()
    );

    // A fork is a copy of the same conversation, so it inherits the
    // mark — and with it the save refusal.
    assert!(via_new.fork("t1").is_incognito());
}

#[test]
fn saving_an_incognito_session_is_refused_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    // A sessions dir that does not exist yet: the refusal must happen
    // before the save creates anything, not after.
    let sessions_dir = dir.path().join("sessions");
    let mut session = Session::new_incognito("m");
    session.user("a secret that stays in memory");

    let err = session.save(&sessions_dir).unwrap_err();
    let message = format!("{err:#}");
    assert!(message.contains("incognito"), "{message}");

    assert!(
        !sessions_dir.join(format!("{}.jsonl", session.id)).exists(),
        "no session file may appear for an incognito session"
    );
    assert!(
        !sessions_dir.exists(),
        "the refusal precedes directory creation, so nothing is left behind"
    );
}

#[test]
fn a_file_written_before_incognito_existed_loads_as_not_incognito() {
    let dir = tempfile::tempdir().unwrap();
    // No `incognito` key in the header at all — the shape every file
    // written before this field existed has.
    let path = session_file(
        &dir,
        "pre-incognito.jsonl",
        "{\"version\":6,\"id\":\"old\",\"model\":\"m\",\"created_ms\":1}\n\
             {\"role\":\"user\",\"content\":\"hi\",\"at_ms\":1}\n",
    );

    let session = Session::load(&path).unwrap();
    assert!(!session.incognito);
    assert!(!session.is_incognito());

    let (tolerant, report) = Session::load_tolerant(&path).unwrap();
    assert!(report.is_clean());
    assert!(!tolerant.is_incognito());
}

#[test]
fn a_header_marked_incognito_loads_as_incognito_and_then_refuses_to_save() {
    // `save` never writes such a file, but an explicitly exported
    // transcript can carry the mark; loading it must surface the mark
    // in memory, and saving that session must refuse in turn.
    let dir = tempfile::tempdir().unwrap();
    let path = session_file(
        &dir,
        "exported-incognito.jsonl",
        "{\"version\":6,\"id\":\"exp\",\"model\":\"m\",\"created_ms\":1,\"incognito\":true}\n\
             {\"role\":\"user\",\"content\":\"hi\",\"at_ms\":1}\n",
    );

    let session = Session::load(&path).unwrap();
    assert!(session.incognito);
    assert!(session.is_incognito());
    assert_eq!(session.messages.len(), 1);

    let out = dir.path().join("elsewhere");
    let err = session.save(&out).unwrap_err();
    assert!(format!("{err:#}").contains("incognito"), "{err:#}");
    assert!(!out.exists());
}

#[test]
fn a_normal_session_still_round_trips_through_disk_as_not_incognito() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::new("m");
    session.user("hi");
    let path = session.save(dir.path()).unwrap();

    let back = Session::load(&path).unwrap();
    assert!(!back.is_incognito());
    assert_eq!(back.messages, session.messages);
}
