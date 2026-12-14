//! Wave-6 HA-14 — keyboard stack: every Esc / Ctrl+C peels exactly one layer.
//!
//! Nested surfaces (a modal over a palette over the session, for example)
//! pile up in a stack. The invariant of this module is deliberately small:
//!
//! * One press peels at most one layer — the top one. Esc never reaches
//!   through the top layer to close the ones beneath it, and neither does
//!   Ctrl+C.
//! * Layers drain in stack order: last pushed is first peeled.
//! * A press on an empty stack peels nothing and returns `None`. That
//!   `None` is distinct from peeling a layer and is the quit path: the
//!   caller quits only when a press finds no layer left to peel.
//!
//! This is a pure core. It reads no files, opens no sockets, watches no
//! terminal and holds no global state. The caller pushes a layer name when
//! it opens a surface and calls [`KeyStack::press_esc`] or
//! [`KeyStack::press_ctrl_c`] when a key arrives. Layer names are stored
//! verbatim — duplicates are allowed, because the same kind of surface can
//! legitimately nest inside itself.
//!
//! [`run`] is the JSON-shaped entry point: it builds a stack from the
//! `layers` array in the input (bottom first, optional, default empty),
//! applies one `key` press or a `presses` sequence in order, and returns a
//! receipt naming what was peeled, what remains, and whether a press hit
//! the empty stack (the quit signal).

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-key-stack/1";

/// A stack of open layers, bottom first: the last element is the top layer
/// and therefore the next one a press peels.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyStack {
    /// Open layers, bottom first. The top layer is the last element.
    pub layers: Vec<String>,
}

impl KeyStack {
    /// An empty stack: the next press is the quit signal.
    pub fn new() -> Self {
        Self { layers: Vec::new() }
    }

    /// Open a new top layer.
    ///
    /// The name is stored verbatim. Pushing never removes or reorders the
    /// layers beneath it.
    pub fn push(&mut self, layer: &str) {
        self.layers.push(layer.to_owned());
    }

    /// Ctrl+C: peel exactly one layer, the top one.
    ///
    /// Returns the peeled layer, or `None` when the stack is empty. `None`
    /// is not a peeled blank layer — it is the quit signal, and it is the
    /// only answer an empty stack gives, however often it is pressed.
    pub fn press_ctrl_c(&mut self) -> Option<String> {
        self.layers.pop()
    }

    /// Esc: peel exactly one layer, the top one.
    ///
    /// Same single-peel rule as [`press_ctrl_c`](Self::press_ctrl_c): one
    /// press, one layer, never more. `None` on an empty stack is the quit
    /// signal.
    pub fn press_esc(&mut self) -> Option<String> {
        self.layers.pop()
    }

    /// Number of layers currently open.
    pub fn depth(&self) -> usize {
        self.layers.len()
    }

    /// Whether no layer is open, so the next press quits.
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// The top layer, without peeling it.
    pub fn peek(&self) -> Option<&str> {
        self.layers.last().map(String::as_str)
    }

    /// Apply the presses in `input` to a clone of this stack and return the
    /// receipt; `self` is not mutated.
    ///
    /// The starting layers are this stack's layers, unless `input` carries
    /// its own `layers` array, which then names the starting stack instead.
    /// Presses come from `presses` (in order) or a single `key`, exactly as
    /// in the free [`run`] entry point.
    pub fn run(&self, input: &Value) -> Result<Value> {
        let starting = match input.get("layers") {
            Some(_) => parse_layers(input)?,
            None => self.layers.clone(),
        };
        let presses = parse_presses(input)?;
        Ok(receipt(&starting, &presses))
    }
}

/// Parse the optional `layers` array (bottom first) from `input`.
///
/// Absent means an empty stack. Anything present that is not an array of
/// strings is an error rather than a silently shortened stack.
fn parse_layers(input: &Value) -> Result<Vec<String>> {
    match input.get("layers") {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut layers = Vec::with_capacity(items.len());
            for item in items {
                let layer = item
                    .as_str()
                    .ok_or_else(|| anyhow!("'layers' entries must be strings"))?;
                layers.push(layer.to_owned());
            }
            Ok(layers)
        }
        Some(_) => Err(anyhow!("'layers' must be an array of strings")),
    }
}

/// Canonical name for one press, or `None` for an unrecognised key.
///
/// `esc` and `ctrl_c` are the canonical names; `escape`, `ctrl-c` and
/// `ctrl+c` are accepted spellings of the same two presses. Matching is
/// case-insensitive and ignores surrounding whitespace.
fn canonical_press(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "esc" | "escape" => Some("esc"),
        "ctrl_c" | "ctrl-c" | "ctrl+c" => Some("ctrl_c"),
        _ => None,
    }
}

/// Read the presses to apply from `presses` or a single `key`.
///
/// `presses` (an array of strings, applied in order) wins when present;
/// otherwise `key` names exactly one press. Every name is validated before
/// any layer is peeled, so an unknown key is an error and never a partial
/// drain reported as success.
fn parse_presses(input: &Value) -> Result<Vec<String>> {
    let names: Vec<String> = match input.get("presses") {
        Some(Value::Array(items)) => {
            let mut names = Vec::with_capacity(items.len());
            for item in items {
                let name = item
                    .as_str()
                    .ok_or_else(|| anyhow!("'presses' entries must be strings"))?;
                names.push(name.to_owned());
            }
            names
        }
        Some(_) => return Err(anyhow!("'presses' must be an array of strings")),
        None => {
            let key = input
                .get("key")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("missing 'key' string or 'presses' array"))?;
            vec![key.to_owned()]
        }
    };
    let mut presses = Vec::with_capacity(names.len());
    for name in &names {
        let canonical = canonical_press(name)
            .ok_or_else(|| anyhow!("unknown key '{name}'; expected 'esc' or 'ctrl_c'"))?;
        presses.push(canonical.to_owned());
    }
    Ok(presses)
}

/// Apply already-validated `presses` to a stack starting as `layers`
/// (bottom first) and build the receipt.
///
/// Each press pops at most one layer. Once a press finds the stack empty,
/// `quit` is set — that press is the quit signal — and no further layer can
/// be peeled, so later presses change nothing.
fn receipt(layers: &[String], presses: &[String]) -> Value {
    let mut stack = KeyStack {
        layers: layers.to_vec(),
    };
    let mut popped: Vec<String> = Vec::new();
    let mut quit = false;
    for press in presses {
        let peeled = if press == "ctrl_c" {
            stack.press_ctrl_c()
        } else {
            stack.press_esc()
        };
        match peeled {
            Some(layer) => popped.push(layer),
            None => quit = true,
        }
    }
    let remaining = stack.layers.clone();
    let reason = if quit {
        "a press on an empty stack is the quit signal; it peels no layer"
    } else if popped.len() == presses.len() && presses.len() > 1 {
        "each press peeled exactly one layer, in stack order"
    } else {
        "one press peeled exactly one layer"
    };
    json!({
        "schema": SCHEMA,
        "kind": "key_stack",
        "presses": presses,
        "popped": popped,
        "peeled": popped.last(),
        "layers": remaining,
        "remaining": remaining,
        "depth": remaining.len(),
        "empty": remaining.is_empty(),
        "quit": quit,
        "should_quit": quit,
        "reason": reason,
    })
}

/// Build a one-shot stack from JSON args and press it once (or repeatedly).
///
/// Args must be an object with an optional `layers` array of strings
/// (bottom first, default empty) and either a `key` string (`"esc"` or
/// `"ctrl_c"`) or a `presses` array of such strings. The receipt names
/// every peeled layer in peel order, the layers that remain, and `quit`:
/// `true` only when a press arrived on an empty stack.
pub fn run(input: &Value) -> Result<Value> {
    let layers = parse_layers(input)?;
    let presses = parse_presses(input)?;
    Ok(receipt(&layers, &presses))
}
