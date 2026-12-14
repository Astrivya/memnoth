//! Wave-6 HA-08 — line input editing core: word motions, kill, yank and undo
//! on a single line buffer.
//!
//! Pure model: no I/O, no terminal handling, no global state. The
//! caller owns the prompt line; this type owns the text, a byte-offset
//! cursor, a kill buffer and the undo history of prior texts.
//!
//! Rules:
//!
//! * A word character is alphanumeric or `_`. Everything else is a
//!   separator.
//! * [`Line::word_left`] lands on the start of the word at or before
//!   the cursor. [`Line::word_right`] lands on the end of the word at
//!   or after the cursor. Both skip separators first, and both stay
//!   put at the ends of the line.
//! * [`Line::kill_word`] removes the text from the cursor to the end
//!   of the word under the [`Line::word_right`] rule and stores it in
//!   the kill buffer, replacing what was there. At the end of the
//!   line it changes nothing, kill buffer included.
//! * [`Line::yank`] inserts the kill buffer at the cursor and leaves
//!   the cursor just after the inserted text. An empty kill buffer
//!   changes nothing.
//! * Mutations ([`Line::kill_word`], [`Line::yank`]) push the prior
//!   text onto the history first. [`Line::undo`] restores the most
//!   recent prior text and clamps the cursor into the restored line.
//!   Motions never push history, and undo on empty history is a no-op.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Declared schema of the receipt document returned by [`run`].
pub const SCHEMA: &str = "mn-input-editing/1";

/// One editable line: text, cursor, kill buffer and undo history.
///
/// `cursor` is a byte offset into `text`, kept on a char boundary and
/// clamped to the text length by every operation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    /// The current line text.
    pub text: String,
    /// Byte offset of the cursor within `text`.
    pub cursor: usize,
    /// Text removed by the most recent [`Line::kill_word`].
    pub killed: String,
    /// Prior texts, oldest first; the last entry is what
    /// [`Line::undo`] restores next.
    pub history: Vec<String>,
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

impl Line {
    /// A line holding `text` with the cursor at its end.
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = text.len();
        Self {
            text,
            cursor,
            killed: String::new(),
            history: Vec::new(),
        }
    }

    /// A line holding `text` with the cursor at `cursor`, clamped to
    /// the text length and snapped back to a char boundary.
    pub fn with_cursor(text: impl Into<String>, cursor: usize) -> Self {
        let mut line = Self::new(text);
        line.cursor = cursor;
        line.normalize_cursor();
        line
    }

    /// Keep the cursor inside the text and on a char boundary.
    fn normalize_cursor(&mut self) {
        if self.cursor > self.text.len() {
            self.cursor = self.text.len();
        }
        while self.cursor > 0 && !self.text.is_char_boundary(self.cursor) {
            self.cursor -= 1;
        }
    }

    /// Byte offset of the start of the word at or before the cursor.
    fn word_left_target(&self) -> usize {
        let chars: Vec<(usize, char)> = self.text.char_indices().collect();
        let mut index = chars.partition_point(|(offset, _)| *offset < self.cursor);
        while index > 0 && !is_word_char(chars[index - 1].1) {
            index -= 1;
        }
        while index > 0 && is_word_char(chars[index - 1].1) {
            index -= 1;
        }
        if index < chars.len() {
            chars[index].0
        } else {
            self.text.len()
        }
    }

    /// Byte offset of the end of the word at or after the cursor.
    fn word_right_target(&self) -> usize {
        let chars: Vec<(usize, char)> = self.text.char_indices().collect();
        let mut index = chars.partition_point(|(offset, _)| *offset < self.cursor);
        while index < chars.len() && !is_word_char(chars[index].1) {
            index += 1;
        }
        while index < chars.len() && is_word_char(chars[index].1) {
            index += 1;
        }
        if index < chars.len() {
            chars[index].0
        } else {
            self.text.len()
        }
    }

    /// Snapshot the current text so [`undo`](Self::undo) can restore it.
    fn push_history(&mut self) {
        self.history.push(self.text.clone());
    }

    /// Move the cursor to the start of the word at or before it.
    pub fn word_left(&mut self) {
        self.normalize_cursor();
        self.cursor = self.word_left_target();
    }

    /// Move the cursor to the end of the word at or after it.
    pub fn word_right(&mut self) {
        self.normalize_cursor();
        self.cursor = self.word_right_target();
    }

    /// Remove the text from the cursor to the end of its word and
    /// store it in the kill buffer.
    ///
    /// The prior text is pushed onto the history first. When there is
    /// no word ahead of the cursor, nothing changes — kill buffer
    /// included — and no history entry is made.
    pub fn kill_word(&mut self) {
        self.normalize_cursor();
        let target = self.word_right_target();
        if target == self.cursor {
            return;
        }
        self.push_history();
        self.killed = self.text[self.cursor..target].to_owned();
        self.text.replace_range(self.cursor..target, "");
        self.normalize_cursor();
    }

    /// Insert the kill buffer at the cursor.
    ///
    /// The prior text is pushed onto the history first and the cursor
    /// lands just after the inserted text. An empty kill buffer
    /// changes nothing and makes no history entry.
    pub fn yank(&mut self) {
        if self.killed.is_empty() {
            return;
        }
        self.normalize_cursor();
        self.push_history();
        let killed = self.killed.clone();
        self.text.insert_str(self.cursor, &killed);
        self.cursor += killed.len();
        self.normalize_cursor();
    }

    /// Restore the most recent prior text from the history.
    ///
    /// The cursor is clamped into the restored text. With empty
    /// history this changes nothing.
    pub fn undo(&mut self) {
        let Some(previous) = self.history.pop() else {
            return;
        };
        self.text = previous;
        self.normalize_cursor();
    }
}

/// CLI-shaped entry point: build a [`Line`] from a JSON object, apply
/// the requested operations in order, and return a receipt carrying
/// the resulting text, cursor, kill buffer and history.
///
/// Input fields:
///
/// * `text` — required string, the initial line text.
/// * `cursor` — optional byte offset, defaulting to the end of
///   `text`. It must lie inside `text` on a char boundary.
/// * `killed` — optional string, the initial kill buffer.
/// * `op` — one operation name, or `ops` — an array of operation
///   names applied in order. Names are `word_left`, `word_right`,
///   `kill_word`, `yank` and `undo`. With neither, the receipt simply
///   describes the initial line.
pub fn run(args: &Value) -> Result<Value> {
    let text = args
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("input-editing arguments require a 'text' string"))?
        .to_owned();
    let cursor = match args.get("cursor") {
        None => text.len(),
        Some(value) => {
            let raw = value
                .as_u64()
                .ok_or_else(|| anyhow!("input-editing 'cursor' must be a non-negative integer"))?;
            usize::try_from(raw).map_err(|_| {
                anyhow!("input-editing 'cursor' {raw} exceeds this platform's usize")
            })?
        }
    };
    if cursor > text.len() || !text.is_char_boundary(cursor) {
        bail!(
            "input-editing 'cursor' {cursor} is not a char boundary inside text of length {}",
            text.len()
        );
    }
    let killed = match args.get("killed") {
        None => String::new(),
        Some(value) => value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("input-editing 'killed' must be a string"))?,
    };
    let ops = operation_names(args)?;

    let mut line = Line::with_cursor(text, cursor);
    line.killed = killed;
    for op in &ops {
        match op.as_str() {
            "word_left" => line.word_left(),
            "word_right" => line.word_right(),
            "kill_word" => line.kill_word(),
            "yank" => line.yank(),
            "undo" => line.undo(),
            other => bail!("input-editing unknown operation '{other}'"),
        }
    }

    Ok(json!({
        "schema": SCHEMA,
        "text": line.text,
        "cursor": line.cursor,
        "killed": line.killed,
        "history": line.history,
        "history_len": line.history.len(),
        "ops": ops,
    }))
}

fn operation_names(args: &Value) -> Result<Vec<String>> {
    if let Some(ops) = args.get("ops") {
        let list = ops
            .as_array()
            .ok_or_else(|| anyhow!("input-editing 'ops' must be an array of strings"))?;
        let mut names = Vec::with_capacity(list.len());
        for entry in list {
            let name = entry
                .as_str()
                .ok_or_else(|| anyhow!("input-editing 'ops' entries must be strings"))?;
            names.push(name.to_owned());
        }
        return Ok(names);
    }
    match args.get("op") {
        None => Ok(Vec::new()),
        Some(value) => {
            let name = value
                .as_str()
                .ok_or_else(|| anyhow!("input-editing 'op' must be a string"))?;
            Ok(vec![name.to_owned()])
        }
    }
}
