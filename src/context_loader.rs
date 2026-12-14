//! Wave-6 HA-31 — Context-injection loader precedence core.
//!
//! One loader feeds both the prompt and `doctor`: the prompt injects what
//! [`load`] returns, and `doctor` reports that same list, so what a person is
//! told will be injected is exactly what gets injected, in the same order.
//!
//! Precedence is path depth, root first. An ancestor file (a shallower path)
//! is ordered before a nested file below it, so general rules land first and
//! nested rules follow them. The sort is stable: files at the same depth
//! keep the order the caller supplied them in.
//!
//! Provenance is never synthesised. Every [`Piece`] names its source path in
//! `source`, and its `text` is that file's content verbatim. An empty file
//! list loads to zero pieces — an honest empty, not a placeholder piece.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-context-loader/1";

/// One loaded context piece: a file's content, its provenance, and its place
/// in the injection sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    /// Provenance: the path this piece was loaded from.
    pub source: String,
    /// 0-based position in the injection sequence, assigned by [`load`]
    /// after sorting, so `order` is the sequence `doctor` and the prompt
    /// share.
    pub order: u32,
    /// File content, verbatim.
    pub text: String,
}

/// Depth of `path`: its number of non-empty components, counting both `/`
/// and `\` as separators and ignoring `.` components. A root file such as
/// `AGENTS.md` is depth 1; each nested directory adds one.
fn path_depth(path: &str) -> u32 {
    let depth = path
        .split(['/', '\\'])
        .filter(|component| !component.is_empty() && *component != ".")
        .count();
    u32::try_from(depth).unwrap_or(u32::MAX)
}

/// Load `(path, content)` files into ordered pieces, root first.
///
/// Files are sorted stably by path depth and then numbered `0, 1, 2, …` in
/// that order, so an ancestor always precedes everything nested below it
/// regardless of the order the caller discovered them in. Each piece carries
/// its file's path as `source` and its content as `text`, unchanged. The
/// caller owns reading the files; this function owns precedence only.
pub fn load(files: &[(String, String)]) -> Vec<Piece> {
    let mut ordered: Vec<&(String, String)> = files.iter().collect();
    ordered.sort_by_key(|(path, _content)| path_depth(path));
    ordered
        .iter()
        .enumerate()
        .map(|(index, (path, content))| Piece {
            source: path.clone(),
            order: u32::try_from(index).unwrap_or(u32::MAX),
            text: content.clone(),
        })
        .collect()
}

/// Receipt-shaped entry point: load the `files` named in a JSON object and
/// return the ordered pieces with their provenance.
///
/// Input is `{"files": [{"path": …, "content": …}, …]}`; a two-element
/// `[path, content]` array is also accepted per entry. A missing `files`
/// key, or an empty array, is an honest empty load: zero pieces, reported
/// as such. An entry without string `path` and `content` is refused by
/// index rather than silently dropped, because a dropped entry would lose
/// its provenance.
pub fn run(input: &Value) -> Result<Value> {
    let files = parse_files(input)?;
    Ok(receipt(&load(&files)))
}

fn parse_files(input: &Value) -> Result<Vec<(String, String)>> {
    match input.get("files") {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(index, item)| parse_entry(item, index))
            .collect(),
        Some(_) => Err(anyhow!(
            "'files' must be an array of {{path, content}} entries"
        )),
    }
}

fn parse_entry(item: &Value, index: usize) -> Result<(String, String)> {
    match item {
        Value::Object(_) => {
            let path = item
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("files[{index}] is missing a 'path' string"))?;
            let content = item
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("files[{index}] is missing a 'content' string"))?;
            Ok((path.to_string(), content.to_string()))
        }
        Value::Array(pair) => {
            let [path, content] = pair.as_slice() else {
                return Err(anyhow!(
                    "files[{index}] must be a [path, content] pair of strings"
                ));
            };
            let (Some(path), Some(content)) = (path.as_str(), content.as_str()) else {
                return Err(anyhow!(
                    "files[{index}] must be a [path, content] pair of strings"
                ));
            };
            Ok((path.to_string(), content.to_string()))
        }
        _ => Err(anyhow!(
            "files[{index}] must be an object with 'path' and 'content' strings"
        )),
    }
}

fn receipt(pieces: &[Piece]) -> Value {
    json!({
        "schema": SCHEMA,
        "count": pieces.len(),
        "empty": pieces.is_empty(),
        "pieces": pieces
            .iter()
            .map(|piece| {
                json!({
                    "order": piece.order,
                    "source": piece.source,
                    "provenance": { "source": piece.source },
                    "text": piece.text,
                })
            })
            .collect::<Vec<Value>>(),
        "sources": pieces.iter().map(|piece| &piece.source).collect::<Vec<_>>(),
    })
}
