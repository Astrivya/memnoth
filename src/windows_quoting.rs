//! Wave-6 MC-40 — Windows command-line quoting.
//!
//! Paths with spaces must survive being placed on a command line and read
//! back by the positional splitter a Windows process applies. [`quote_arg`]
//! is the inverse of that splitter for a single argument: it leaves a plain
//! argument untouched, wraps an argument that is empty or contains a space,
//! a tab or a quote in double quotes, backslash-escapes every internal
//! quote, doubles a run of backslashes that precedes an internal quote, and
//! doubles trailing backslashes so they cannot escape the closing quote.
//!
//! [`split_command_line`] is the matching positional split: whitespace
//! delimits arguments outside quotes, a quote toggles the quoted state, and
//! a backslash run before a quote resolves by the usual rule -- an even run
//! yields half as many literal backslashes and the quote toggles, an odd run
//! yields half (rounded down) plus a literal quote. Backslashes before any
//! other character are literal. [`unquote_roundtrip`] proves the pair agree
//! for a whole argument list, and [`run`] turns that into JSON receipts.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-windows-quoting/1";

/// Quote one argument for a Windows command line.
///
/// A plain argument (non-empty, no space, tab or quote) is returned as-is.
/// Anything else is wrapped in double quotes: internal quotes are escaped
/// with a backslash, a backslash run preceding an internal quote is doubled
/// first, and trailing backslashes are doubled so the closing quote is not
/// escaped.
pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut quoted = String::with_capacity(arg.len() + 2);
    quoted.push('"');
    let mut chars = arg.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\\' => {
                let mut run = 1;
                while matches!(chars.peek(), Some('\\')) {
                    chars.next();
                    run += 1;
                }
                // Double the run when it precedes a quote (which the next
                // iteration escapes) or ends the argument (where it would
                // otherwise escape the closing quote added below).
                let doubled = matches!(chars.peek(), Some('"') | None);
                for _ in 0..if doubled { run * 2 } else { run } {
                    quoted.push('\\');
                }
            }
            '"' => {
                quoted.push('\\');
                quoted.push('"');
            }
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

/// Join arguments into one command line, quoting each with [`quote_arg`].
pub fn quote_args(args: &[String]) -> String {
    args.iter()
        .map(|arg| quote_arg(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Split a command line into positional arguments.
///
/// This is the parser [`quote_arg`] is written against: whitespace outside
/// quotes delimits, quotes toggle the quoted state and are not part of the
/// argument, and backslash runs before a quote resolve as documented above.
pub fn split_command_line(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut has_arg = false;
    let mut chars = line.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\\' => {
                let mut run = 1;
                while matches!(chars.peek(), Some('\\')) {
                    chars.next();
                    run += 1;
                }
                has_arg = true;
                if matches!(chars.peek(), Some('"')) {
                    chars.next();
                    if run % 2 == 0 {
                        for _ in 0..run / 2 {
                            current.push('\\');
                        }
                        in_quotes = !in_quotes;
                    } else {
                        for _ in 0..(run - 1) / 2 {
                            current.push('\\');
                        }
                        current.push('"');
                    }
                } else {
                    for _ in 0..run {
                        current.push('\\');
                    }
                }
            }
            '"' => {
                has_arg = true;
                in_quotes = !in_quotes;
            }
            ' ' | '\t' if !in_quotes => {
                if has_arg {
                    args.push(std::mem::take(&mut current));
                    has_arg = false;
                }
            }
            other => {
                has_arg = true;
                current.push(other);
            }
        }
    }
    if has_arg {
        args.push(current);
    }
    args
}

/// True when quoting `args` into one command line and splitting it back
/// positionally returns exactly `args`.
pub fn unquote_roundtrip(args: &[String]) -> bool {
    split_command_line(&quote_args(args)).as_slice() == args
}

fn strings_from(value: &Value, field: &str) -> Result<Vec<String>> {
    let array = value
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing '{field}' array of strings"))?;
    array
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .map(ToString::to_string)
                .ok_or_else(|| anyhow!("'{field}' entries must be strings"))
        })
        .collect()
}

fn receipt(action: &str, args: Vec<String>) -> Value {
    let quoted: Vec<String> = args.iter().map(|arg| quote_arg(arg)).collect();
    let command_line = quoted.join(" ");
    let parsed = split_command_line(&command_line);
    let roundtrips = parsed.as_slice() == args.as_slice();
    json!({
        "schema": SCHEMA,
        "action": action,
        "args": args,
        "quoted": quoted,
        "command_line": command_line,
        "parsed": parsed,
        "count": args.len(),
        "roundtrips": roundtrips,
    })
}

/// CLI-shaped entry point.
///
/// * `quote` -- an `args` array of strings in, the quoted arguments, the
///   joined `command_line`, the positionally `parsed` arguments and a
///   `roundtrips` flag out.
/// * `roundtrip` -- the same receipt, named for the check it performs.
///
/// Unknown actions and malformed inputs are errors, never silent defaults.
pub fn run(args: &Value) -> Result<Value> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'action' string"))?;
    match action {
        "quote" | "roundtrip" => Ok(receipt(action, strings_from(args, "args")?)),
        other => Err(anyhow!("unknown windows quoting action '{other}'")),
    }
}
