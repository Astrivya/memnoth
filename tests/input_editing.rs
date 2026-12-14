//! HA-08 receipt tests: word motions land on word boundaries,
//! kill + yank round-trips, and undo restores the prior text.
//!
//! The module is included by path so these tests run without any
//! change to the library's module list. Integrating it into the
//! binary only adds a `pub mod` line in `src/lib.rs`; the tests keep
//! compiling either way.

#[path = "../src/input_editing.rs"]
mod input_editing;

use input_editing::{Line, SCHEMA, run};
use serde_json::json;

#[test]
fn word_motions_land_on_word_boundaries() {
    // "hello brave world": hello 0..5, brave 6..11, world 12..17.
    let mut line = Line::with_cursor("hello brave world", 17);
    line.word_left();
    assert_eq!(line.cursor, 12, "start of 'world'");
    line.word_left();
    assert_eq!(line.cursor, 6, "start of 'brave'");
    line.word_left();
    assert_eq!(line.cursor, 0, "start of 'hello'");
    line.word_left();
    assert_eq!(line.cursor, 0, "left edge stays put");

    line.word_right();
    assert_eq!(line.cursor, 5, "end of 'hello'");
    line.word_right();
    assert_eq!(line.cursor, 11, "end of 'brave'");
    line.word_right();
    assert_eq!(line.cursor, 17, "end of 'world'");
    line.word_right();
    assert_eq!(line.cursor, 17, "right edge stays put");

    // Mid-word: left lands on this word's start, right on its end.
    let mut mid = Line::with_cursor("hello brave world", 8);
    mid.word_left();
    assert_eq!(mid.cursor, 6);
    let mut mid = Line::with_cursor("hello brave world", 8);
    mid.word_right();
    assert_eq!(mid.cursor, 11);

    // Separators are skipped: '_' joins a word, '.' does not.
    // "foo.bar_baz qux": foo 0..3, bar_baz 4..11, qux 12..15.
    let mut punct = Line::with_cursor("foo.bar_baz qux", 0);
    punct.word_right();
    assert_eq!(punct.cursor, 3, "end of 'foo'");
    punct.word_right();
    assert_eq!(punct.cursor, 11, "end of 'bar_baz' past the '.'");
    punct.word_left();
    assert_eq!(punct.cursor, 4, "start of 'bar_baz'");

    // Motions never change the text or make history, and the receipt
    // entry point reports the same landing positions.
    assert_eq!(line.text, "hello brave world");
    assert!(line.history.is_empty());
    let receipt = run(&json!({
        "text": "hello brave world",
        "cursor": 17,
        "ops": ["word_left", "word_left", "word_right"],
    }))
    .expect("motions apply");
    assert_eq!(receipt["schema"], SCHEMA);
    // 17 -> 12 (start of 'world') -> 6 (start of 'brave') -> 11 (end of 'brave').
    assert_eq!(receipt["cursor"], 11);
    assert_eq!(receipt["text"], "hello brave world");
    assert_eq!(receipt["history_len"], 0);
}

#[test]
fn kill_word_and_yank_round_trip() {
    let mut line = Line::with_cursor("hello brave world", 0);
    line.kill_word();
    assert_eq!(line.text, " brave world");
    assert_eq!(line.killed, "hello");
    assert_eq!(line.cursor, 0);
    assert_eq!(line.history.len(), 1);

    line.yank();
    assert_eq!(line.text, "hello brave world");
    assert_eq!(line.cursor, 5, "cursor lands after the yanked text");
    assert_eq!(line.killed, "hello", "yank keeps the kill buffer");
    assert_eq!(line.history.len(), 2);

    // Mid-word kill takes only the rest of that word.
    let mut mid = Line::with_cursor("hello world", 2);
    mid.kill_word();
    assert_eq!(mid.text, "he world");
    assert_eq!(mid.killed, "llo");
    mid.yank();
    assert_eq!(mid.text, "hello world");
    assert_eq!(mid.cursor, 5);

    // At the end of the line there is no word to kill: text, kill
    // buffer and history all stay as they were.
    let mut end = Line::with_cursor("hello", 5);
    end.killed = "keep".to_owned();
    end.kill_word();
    assert_eq!(end.text, "hello");
    assert_eq!(end.killed, "keep");
    assert!(end.history.is_empty());

    // The receipt entry point round-trips the same way in one call.
    let receipt = run(&json!({
        "text": "hello brave world",
        "cursor": 0,
        "ops": ["kill_word", "yank"],
    }))
    .expect("kill then yank applies");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["text"], "hello brave world");
    assert_eq!(receipt["killed"], "hello");
    assert_eq!(receipt["cursor"], 5);
    assert_eq!(receipt["history_len"], 2);
}

#[test]
fn undo_restores_prior_text() {
    let mut line = Line::with_cursor("hello brave world", 0);
    line.kill_word();
    assert_eq!(line.text, " brave world");
    line.undo();
    assert_eq!(
        line.text, "hello brave world",
        "undo restores the killed text"
    );
    assert!(line.history.is_empty());

    // Each mutation is one undo step, unwound newest first.
    let mut steps = Line::with_cursor("hello brave world", 0);
    steps.kill_word();
    steps.yank();
    steps.undo();
    assert_eq!(steps.text, " brave world", "first undo reverts the yank");
    steps.undo();
    assert_eq!(
        steps.text, "hello brave world",
        "second undo reverts the kill"
    );
    steps.undo();
    assert_eq!(steps.text, "hello brave world", "empty history is a no-op");

    // The receipt entry point agrees: kill then undo in one call
    // leaves the original text and no history behind.
    let receipt = run(&json!({
        "text": "hello brave world",
        "cursor": 0,
        "ops": ["kill_word", "undo"],
    }))
    .expect("kill then undo applies");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["text"], "hello brave world");
    assert_eq!(receipt["history_len"], 0);
    assert_eq!(receipt["history"], json!([]));
}
