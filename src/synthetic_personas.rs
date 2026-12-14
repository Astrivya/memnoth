//! Synthetic teammate personas (F87).
//!
//! A synthetic persona is a named stand-in used in rehearsals, demos and
//! simulations. It is never a real teammate, and nothing it emits may be
//! mistaken for one. This module is the single, pure source of truth for
//! that rule: no files, no network, no clock, no model.
//!
//! Three rules hold, with zero impersonation incidents as the bar:
//!
//! * **Every output is labelled `SYNTHETIC`.** [`create`], [`Persona::to_receipt`]
//!   and [`run`] put the [`SYNTHETIC_MARKER`] in the marker field, the display
//!   label and the rendered text, so a labelled output can never be quoted
//!   as coming from a person.
//! * **Real person ids are refused, fail-closed.** Only ids carrying the
//!   `synthetic-` prefix ([`SYNTHETIC_PREFIX`]) are accepted. A bare name, a
//!   handle or an email-shaped id is treated as a real person id and refused,
//!   because the module cannot prove otherwise.
//! * **Unlabelled text halts.** [`halt_if_unlabelled`] is the halt rule: any
//!   text without the `SYNTHETIC` marker must stop rather than be passed on
//!   as persona output.

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-synthetic-personas/1";

/// Marker carried by every output this module emits.
pub const SYNTHETIC_MARKER: &str = "SYNTHETIC";

/// Prefix a persona id must carry to be accepted as synthetic.
pub const SYNTHETIC_PREFIX: &str = "synthetic-";

/// A synthetic teammate persona: an explicitly synthetic stand-in, never a
/// real person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Persona {
    /// Synthetic identity of the persona, e.g. `synthetic-reviewer-01`.
    /// Echoed into every receipt so an output stays attributable to the
    /// stand-in that produced it, never to a person.
    pub id: String,
    /// Display label of the persona, e.g. `Reviewer`. Rendered outputs
    /// prefix it with the synthetic marker; the raw label is kept only in
    /// the structured `label` field of a receipt.
    pub label: String,
}

impl Persona {
    /// Build a persona, refusing any id that is not a synthetic id.
    ///
    /// A non-`synthetic-` id (a bare name, a handle, an email-shaped id) is
    /// refused as a probable real person id: fail-closed, because accepting
    /// it would let a stand-in speak under a person's identity.
    pub fn try_new(id: &str, label: &str) -> Result<Self> {
        let id = id.trim();
        let label = label.trim();
        if id.is_empty() {
            return Err(anyhow!("refused: synthetic persona id must not be empty"));
        }
        if label.is_empty() {
            return Err(anyhow!(
                "refused: synthetic persona label must not be empty"
            ));
        }
        if !is_synthetic_id(id) {
            return Err(anyhow!("{}", refusal_reason(id)));
        }
        Ok(Self {
            id: id.to_string(),
            label: label.to_string(),
        })
    }

    /// Create a persona receipt; see the free [`create`] function.
    pub fn create(id: &str, label: &str) -> Value {
        create(id, label)
    }

    /// Whether this persona is a synthetic one. Only personas built through
    /// [`Persona::try_new`] should exist, but a hand-built struct is checked
    /// rather than trusted.
    pub fn is_synthetic(&self) -> bool {
        is_synthetic_id(&self.id)
    }

    /// The label as shown to a reader: always carrying the synthetic marker.
    pub fn display_label(&self) -> String {
        labelled(&self.label, "")
    }

    /// Render `body` as output from this persona, labelled synthetic.
    ///
    /// The marker is prefixed unconditionally, so the rendered text always
    /// passes [`halt_if_unlabelled`] and can never be quoted bare.
    pub fn render_text(&self, body: &str) -> String {
        labelled(&self.label, body)
    }

    /// Serialize this persona into an auditable receipt. Every textual field
    /// of the receipt is labelled synthetic.
    pub fn to_receipt(&self) -> Value {
        let text = self.render_text("");
        json!({
            "schema": SCHEMA,
            "id": self.id,
            "label": self.label,
            "display_label": self.display_label(),
            "synthetic": true,
            "synthetic_marker": SYNTHETIC_MARKER,
            "refused": false,
            "halted": false,
            "reason": "synthetic persona; output is labelled SYNTHETIC and \
                       must not be mistaken for a real teammate",
            "text": text,
        })
    }
}

/// Whether `id` is an accepted synthetic persona id: the `synthetic-`
/// prefix followed by a non-empty ascii slug.
pub fn is_synthetic_id(id: &str) -> bool {
    let lower = id.trim().to_ascii_lowercase();
    let Some(suffix) = lower.strip_prefix(SYNTHETIC_PREFIX) else {
        return false;
    };
    !suffix.is_empty()
        && suffix
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Whether `id` must be treated as a real person id and refused: anything
/// that is not an accepted synthetic id.
pub fn is_real_person_id(id: &str) -> bool {
    !id.trim().is_empty() && !is_synthetic_id(id)
}

fn refusal_reason(id: &str) -> String {
    format!(
        "refused: id '{id}' is not a synthetic persona id; real person ids \
         cannot be used as synthetic personas and synthetic ids must use \
         the '{SYNTHETIC_PREFIX}' prefix, e.g. 'synthetic-reviewer-01'"
    )
}

/// Prefix `label` (and optionally `body`) with the synthetic marker.
fn labelled(label: &str, body: &str) -> String {
    let head = format!("[{SYNTHETIC_MARKER}] {label}");
    let body = body.trim();
    if body.is_empty() {
        head
    } else {
        format!("{head}: {body}")
    }
}

/// Create a persona receipt from an id and a label, labelling every output
/// synthetic.
///
/// This infallible entry point never panics and never emits an unlabelled
/// persona: a real person id (or an empty id or label) yields a refused
/// receipt with `refused: true`, `synthetic: false` and `halted: true`,
/// whose own text still carries the marker.
pub fn create(id: &str, label: &str) -> Value {
    match Persona::try_new(id, label) {
        Ok(persona) => persona.to_receipt(),
        Err(error) => {
            let reason = error.to_string();
            let text = format!("[{SYNTHETIC_MARKER}] refused: {reason}");
            json!({
                "schema": SCHEMA,
                "id": id,
                "label": label,
                "display_label": format!("[{SYNTHETIC_MARKER}] refused"),
                "synthetic": false,
                "synthetic_marker": SYNTHETIC_MARKER,
                "refused": true,
                "halted": true,
                "reason": reason,
                "text": text,
            })
        }
    }
}

/// The halt rule: true when `text` carries no synthetic marker and must
/// therefore halt rather than be passed on as persona output.
///
/// The marker is the bracketed token this module emits, `[SYNTHETIC]`. The
/// check is case-insensitive, so `[synthetic]` labels a text, but only the
/// marker counts: prose that merely mentions a synthetic persona without
/// the marker still halts, and empty text halts too.
pub fn halt_if_unlabelled(text: &str) -> bool {
    !text
        .to_uppercase()
        .contains(&format!("[{SYNTHETIC_MARKER}]"))
}

/// CLI-shaped entry point: read a persona (`id` and `label`, flat or under a
/// nested `persona` object) plus an optional `text` (or `message`/`body`)
/// from a JSON object and return its labelled receipt.
///
/// Errors when `id` or `label` is missing or empty, and refuses a real
/// person id outright, so a malformed or impersonating request can never
/// produce a persona receipt. When `text` is supplied it is rendered
/// through the persona, so the receipt's `text` is labelled synthetic.
pub fn run(args: &Value) -> Result<Value> {
    let source = args.get("persona").unwrap_or(args);
    let id = source
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'id' string"))?;
    let label = source
        .get("label")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'label' string"))?;
    let persona = Persona::try_new(id, label)?;
    let mut receipt = persona.to_receipt();
    let body = args
        .get("text")
        .or_else(|| args.get("message"))
        .or_else(|| args.get("body"))
        .and_then(Value::as_str);
    if let Some(body) = body {
        receipt["text"] = json!(persona.render_text(body));
    }
    Ok(receipt)
}
