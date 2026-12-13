//! Tool-definition pinning, Layer 0 (`pinHash/v1`): "is this still the
//! definition that was approved?"
//!
//! A pin is a SHA-256 hash over the canonical form of one tool definition's
//! pinned field set — `name`, `title`, `description`, `inputSchema`,
//! `outputSchema`, and `annotations`. Everything else in a definition
//! (`_meta`, `icons`, and any field not named here) is excluded in v1, so
//! transport or presentation metadata cannot churn a pin. Annotation
//! defaults are materialised before hashing, so omitting an annotation is
//! identical to spelling out its default, while any actual flip — including
//! `readOnlyHint` omitted (meaning `false`) becoming `true` — drifts.
//! Text is hashed byte-exact: whitespace padding inside a description is a
//! change, not formatting noise. Object keys are sorted recursively via
//! [`crate::mrtr::canonical`]; array order is preserved, because the order
//! of `required` or `enum` entries is part of what was approved.
//!
//! [`PinSet`] collects the pins for one server's whole `tools/list` surface.
//! [`PinSet::verify`] compares a freshly listed surface against a pinned
//! one and reports every added, removed, or changed tool as [`Drift`].
//! [`PinSet::block_before_context`] is the same check named for its call
//! site: drift must be refused before the new definitions enter a model's
//! context, so a non-empty result means "do not serve this surface".
//! [`publish_gate`] layers a [`PublishMode`] policy over that drift:
//! report-only always allows, block-on-drift refuses any drift, and
//! block-on-new-tools-only refuses only an added tool. This module is the
//! pure core only — it performs no I/O and wires no enforcement;
//! connecting, storing, and refusing live elsewhere.
//!
//! Binding a pin set to a server's identity (launch command, endpoint,
//! `serverInfo`) is likewise the caller's concern: this module hashes
//! definitions and nothing else.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

/// Annotation defaults from the protocol schema, applied at hash time when
/// a definition omits them. Omission and explicit-default hash identically;
/// a flip from the default always drifts.
const ANNOTATION_DEFAULTS: [(&str, bool); 4] = [
    ("readOnlyHint", false),
    ("destructiveHint", true),
    ("idempotentHint", false),
    ("openWorldHint", true),
];

/// The fields of a tool definition that `pinHash/v1` covers. Presence is
/// significant: an absent field and a present-but-empty one hash
/// differently, because the server said something different either way.
const PINNED_FIELDS: [&str; 5] = [
    "name",
    "title",
    "description",
    "inputSchema",
    "outputSchema",
];

/// `pinHash/v1` for one tool definition: the lowercase hex SHA-256 of the
/// canonical JSON bytes of its pinned field set (see the module docs).
///
/// A non-object definition hashes as its own canonical form, so distinct
/// inputs never collapse even outside the expected `tools/list` shape.
pub fn pin_hash_v1(tool_definition: &Value) -> String {
    let canonical = crate::mrtr::canonical(&canonical_pin_input(tool_definition));
    let bytes = serde_json::to_string(&canonical).unwrap_or_default();
    let digest = Sha256::digest(bytes.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest.iter() {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// The pinned field set of one definition, before canonicalisation.
/// Annotations are always present in the result, with spec defaults
/// materialised for any the definition omitted; extra annotation keys a
/// server sends are kept, so they drift the pin like any other change.
fn canonical_pin_input(tool_definition: &Value) -> Value {
    let Some(map) = tool_definition.as_object() else {
        return tool_definition.clone();
    };
    let mut input = Map::new();
    for field in PINNED_FIELDS {
        if let Some(value) = map.get(field) {
            input.insert(field.to_string(), value.clone());
        }
    }
    input.insert(
        "annotations".to_string(),
        materialized_annotations(map.get("annotations")),
    );
    Value::Object(input)
}

/// The definition's annotations with the four spec defaults filled in where
/// omitted. A non-object `annotations` value is kept verbatim so a malformed
/// definition still hashes to something distinct.
fn materialized_annotations(annotations: Option<&Value>) -> Value {
    match annotations {
        Some(Value::Object(map)) => {
            let mut materialized = map.clone();
            for (key, default) in ANNOTATION_DEFAULTS {
                materialized
                    .entry(key.to_string())
                    .or_insert_with(|| Value::Bool(default));
            }
            Value::Object(materialized)
        }
        Some(other) => other.clone(),
        None => {
            let mut defaults = Map::new();
            for (key, default) in ANNOTATION_DEFAULTS {
                defaults.insert(key.to_string(), Value::Bool(default));
            }
            Value::Object(defaults)
        }
    }
}

/// One tool whose current definition does not match its pin — or that exists
/// on only one side of the comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drift {
    /// The tool name the drift is about.
    pub tool: String,
    /// The pinned hash, or `None` when the tool is new (present only in the
    /// current surface).
    pub expected: Option<String>,
    /// The current hash, or `None` when the tool has been removed (present
    /// only in the pinned surface).
    pub actual: Option<String>,
}

/// The `pinHash/v1` pins for one server's tool surface, keyed by tool name.
///
/// Built from a `tools/list` result at approval time and held unchanged
/// until the owner re-approves. Definitions without a string `name` cannot
/// be keyed and are skipped; if a name appears twice, the last definition
/// wins.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinSet {
    pins: BTreeMap<String, String>,
}

impl PinSet {
    /// An empty pin set: nothing approved yet. Verifying any surface
    /// against it reports every current tool as new.
    pub fn new() -> Self {
        Self::default()
    }

    /// Pin every definition in a `tools/list` result. Accepts the result
    /// object (`{"tools": [...]}`) or a bare array of definitions; any
    /// other shape pins nothing.
    pub fn from_tools_list(tools_list: &Value) -> Self {
        Self {
            pins: pin_map(tool_definitions(tools_list)),
        }
    }

    /// Pin an already-extracted list of tool definitions.
    pub fn from_tool_definitions(definitions: &[Value]) -> Self {
        Self {
            pins: pin_map(definitions.iter().collect()),
        }
    }

    /// The pinned hash for `tool`, if this set covers it.
    pub fn get(&self, tool: &str) -> Option<&str> {
        self.pins.get(tool).map(String::as_str)
    }

    /// How many tools this set pins.
    pub fn len(&self) -> usize {
        self.pins.len()
    }

    /// Whether this set pins nothing.
    pub fn is_empty(&self) -> bool {
        self.pins.is_empty()
    }

    /// Every `(tool name, pin)` pair, in tool-name order.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.pins.iter()
    }

    /// Compare a freshly listed surface (same shapes [`Self::from_tools_list`]
    /// accepts) against this pin set. Returns one [`Drift`] per added,
    /// removed, or changed tool, sorted by tool name; an empty result means
    /// the current surface is exactly the pinned one.
    pub fn verify(&self, current_tools_list: &Value) -> Vec<Drift> {
        let current = pin_map(tool_definitions(current_tools_list));
        let names: BTreeSet<&String> = self.pins.keys().chain(current.keys()).collect();
        let mut drift = Vec::new();
        for name in names {
            let expected = self.pins.get(name);
            let actual = current.get(name);
            if expected != actual {
                drift.push(Drift {
                    tool: name.clone(),
                    expected: expected.cloned(),
                    actual: actual.cloned(),
                });
            }
        }
        drift
    }

    /// The block-before-context check: the drift between this pin set and a
    /// freshly listed surface, to be evaluated *before* the new definitions
    /// are served to a model or published to clients. A non-empty result
    /// means the surface must be refused and the previously pinned one
    /// retained; this helper only reports — refusing is the caller's job.
    pub fn block_before_context(&self, current_tools_list: &Value) -> Vec<Drift> {
        self.verify(current_tools_list)
    }

    /// Merge `other` into a copy of this set. Tools pinned by only one side
    /// are kept; when both sides pin the same tool, `other`'s pin wins, so
    /// a later approval can supersede an earlier one. Neither input is
    /// modified, and an empty set is the identity on either side.
    pub fn union(&self, other: &Self) -> Self {
        let mut pins = self.pins.clone();
        pins.extend(
            other
                .pins
                .iter()
                .map(|(name, hash)| (name.clone(), hash.clone())),
        );
        Self { pins }
    }
}

/// How [`publish_gate`] treats drift between a pin set and the current
/// surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishMode {
    /// Always allow publication; drift is reported on the decision only.
    ReportOnly,
    /// Refuse publication when the drift list is non-empty — any added,
    /// removed, or changed tool blocks.
    BlockOnDrift,
    /// Refuse publication only when the surface adds a tool. A changed or
    /// removed tool alone does not block, but is still reported on the
    /// decision.
    BlockOnNewToolsOnly,
}

/// The outcome of [`publish_gate`]. Both variants carry the full drift list
/// (`PinSet::verify` of the current surface), so an allowed decision still
/// shows the drift that was tolerated and a refused one shows everything
/// that diverged, not only the entries that blocked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateDecision {
    /// The surface may be published.
    Allow {
        /// Every added, removed, or changed tool; empty when clean.
        drift: Vec<Drift>,
    },
    /// The surface must not be published.
    Refuse {
        /// Every added, removed, or changed tool.
        drift: Vec<Drift>,
    },
}

impl GateDecision {
    /// The full drift list carried by this decision, allowed or refused.
    pub fn drift(&self) -> &[Drift] {
        match self {
            GateDecision::Allow { drift } | GateDecision::Refuse { drift } => drift,
        }
    }

    /// Whether this decision allows publication.
    pub fn is_allowed(&self) -> bool {
        matches!(self, GateDecision::Allow { .. })
    }
}

/// Decide whether `current` may be published against `pins` under `mode`.
///
/// `ReportOnly` always allows. `BlockOnDrift` refuses whenever the drift is
/// non-empty. `BlockOnNewToolsOnly` refuses only when a tool was added
/// (a drift entry with no expected pin); changed and removed tools alone
/// allow. Against an empty pin set every current tool is new, so
/// `ReportOnly` allows and lists them, while both blocking modes refuse.
/// The decision always carries the full [`PinSet::verify`] drift list.
pub fn publish_gate(pins: &PinSet, current: &Value, mode: PublishMode) -> GateDecision {
    let drift = pins.verify(current);
    let blocked = match mode {
        PublishMode::ReportOnly => false,
        PublishMode::BlockOnDrift => !drift.is_empty(),
        PublishMode::BlockOnNewToolsOnly => drift.iter().any(|entry| entry.expected.is_none()),
    };
    if blocked {
        GateDecision::Refuse { drift }
    } else {
        GateDecision::Allow { drift }
    }
}

/// Render a publish-gate decision as a compact, deterministic text report.
///
/// The first line is `allowed=true` or `allowed=false`. Each drift entry the
/// decision carries then contributes one line, `<tool> <kind>`, in the order
/// the decision holds them — no sorting is applied here. A kind is `added`
/// when the tool has no pinned hash, `removed` when it has no current hash,
/// and `changed` when both hashes are present. A decision with no drift
/// renders as the single `allowed=...` line, whether allowed or refused.
pub fn render_drift_text(decision: &GateDecision) -> String {
    use std::fmt::Write as _;

    let mut text = format!("allowed={}", decision.is_allowed());
    for entry in decision.drift() {
        let kind = if entry.expected.is_none() {
            "added"
        } else if entry.actual.is_none() {
            "removed"
        } else {
            "changed"
        };
        write!(text, "\n{} {}", entry.tool, kind).expect("writing to a String cannot fail");
    }
    text
}

/// The `pinHash/v1` hash of every named definition in `definitions`, keyed
/// by tool name in name order.
///
/// A pure convenience over [`PinSet::from_tool_definitions`] for a caller
/// that needs the hashes themselves — e.g. to record an approved surface
/// before any pin store exists to load it back from. Unnamed definitions
/// are skipped; on a duplicate name the last definition wins, exactly as
/// in [`PinSet`]. No persistence is implied: storing or loading these
/// hashes is the caller's concern.
pub fn pin_hashes_for_tools(definitions: &[Value]) -> BTreeMap<String, String> {
    PinSet::from_tool_definitions(definitions)
        .iter()
        .map(|(name, hash)| (name.clone(), hash.clone()))
        .collect()
}

/// The definition entries of a `tools/list` result: `{"tools": [...]}` or a
/// bare array. Anything else yields no definitions.
fn tool_definitions(tools_list: &Value) -> Vec<&Value> {
    match tools_list {
        Value::Array(items) => items.iter().collect(),
        Value::Object(map) => map
            .get("tools")
            .and_then(Value::as_array)
            .map(|items| items.iter().collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Hash each named definition, keyed by name. Unnamed definitions are
/// skipped; on a duplicate name the last definition wins.
fn pin_map(definitions: Vec<&Value>) -> BTreeMap<String, String> {
    let mut pins = BTreeMap::new();
    for definition in definitions {
        if let Some(name) = definition.get("name").and_then(Value::as_str) {
            pins.insert(name.to_string(), pin_hash_v1(definition));
        }
    }
    pins
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn definition() -> Value {
        json!({
            "name": "mem_add_fact",
            "description": "Record one fact.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": {"type": "string"},
                    "tags": {"type": "array", "items": {"type": "string"}},
                },
                "required": ["text"],
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": false,
            },
        })
    }

    fn tools_list(definitions: Vec<Value>) -> Value {
        json!({"tools": definitions})
    }

    #[test]
    fn hash_is_a_lowercase_sha256_hex_digest() {
        let hash = pin_hash_v1(&definition());
        assert_eq!(hash.len(), 64, "sha256 hex is 64 characters: {hash}");
        assert!(
            hash.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "lowercase hex only: {hash}"
        );
        assert_eq!(hash, pin_hash_v1(&definition()), "hashing is deterministic");
    }

    #[test]
    fn hash_is_stable_across_key_order() {
        let reordered = json!({
            "annotations": {
                "openWorldHint": false,
                "idempotentHint": false,
                "destructiveHint": false,
                "readOnlyHint": false,
            },
            "inputSchema": {
                "required": ["text"],
                "properties": {
                    "tags": {"items": {"type": "string"}, "type": "array"},
                    "text": {"type": "string"},
                },
                "type": "object",
            },
            "description": "Record one fact.",
            "name": "mem_add_fact",
        });
        assert_eq!(
            pin_hash_v1(&definition()),
            pin_hash_v1(&reordered),
            "a server that serialises its keys in another order pins identically"
        );
    }

    #[test]
    fn omitted_annotations_match_their_explicit_defaults() {
        let mut omitted = definition();
        omitted.as_object_mut().unwrap().remove("annotations");
        let mut explicit_defaults = omitted.clone();
        explicit_defaults["annotations"] = json!({
            "readOnlyHint": false,
            "destructiveHint": true,
            "idempotentHint": false,
            "openWorldHint": true,
        });
        assert_eq!(
            pin_hash_v1(&omitted),
            pin_hash_v1(&explicit_defaults),
            "omission materialises to the spec defaults, so spelling them out is identical"
        );

        let partial = json!({
            "name": "mem_add_fact",
            "description": "Record one fact.",
            "inputSchema": definition()["inputSchema"],
            "annotations": {"readOnlyHint": true},
        });
        let explicit = json!({
            "name": "mem_add_fact",
            "description": "Record one fact.",
            "inputSchema": definition()["inputSchema"],
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": true,
            },
        });
        assert_eq!(pin_hash_v1(&partial), pin_hash_v1(&explicit));
    }

    #[test]
    fn an_annotation_flip_drifts_even_from_an_omission() {
        let base = pin_hash_v1(&definition());
        for (key, flipped) in [
            ("readOnlyHint", true),
            ("destructiveHint", true),
            ("idempotentHint", true),
            ("openWorldHint", true),
        ] {
            let mut def = definition();
            def["annotations"][key] = json!(flipped);
            assert_ne!(pin_hash_v1(&def), base, "{key} flip must drift");
        }

        // Omitted means the default: readOnlyHint omitted is still false,
        // so spelling it true is a privilege flip, not a formatting change.
        let mut omitted = definition();
        omitted.as_object_mut().unwrap().remove("annotations");
        let omitted_hash = pin_hash_v1(&omitted);
        let mut flipped = omitted.clone();
        flipped["annotations"] = json!({"readOnlyHint": true});
        assert_ne!(pin_hash_v1(&flipped), omitted_hash);
    }

    #[test]
    fn whitespace_only_description_drift_still_blocks() {
        let mut padded = definition();
        padded["description"] = json!("Record one fact. ");
        assert_ne!(pin_hash_v1(&padded), pin_hash_v1(&definition()));

        let mut reworded = definition();
        reworded["description"] = json!("Record one fact");
        assert_ne!(pin_hash_v1(&reworded), pin_hash_v1(&definition()));
    }

    #[test]
    fn schema_and_output_schema_changes_drift() {
        let base = pin_hash_v1(&definition());

        let mut tightened = definition();
        tightened["inputSchema"]["required"] = json!(["text", "tags"]);
        assert_ne!(
            pin_hash_v1(&tightened),
            base,
            "a new required parameter drifts"
        );

        let mut retyped = definition();
        retyped["inputSchema"]["properties"]["text"]["type"] = json!("number");
        assert_ne!(pin_hash_v1(&retyped), base);

        let mut with_output = definition();
        with_output["outputSchema"] = json!({"type": "object"});
        assert_ne!(
            pin_hash_v1(&with_output),
            base,
            "adding outputSchema drifts"
        );
    }

    #[test]
    fn title_presence_and_text_are_significant() {
        let base = pin_hash_v1(&definition());

        let mut empty_title = definition();
        empty_title["title"] = json!("");
        assert_ne!(
            pin_hash_v1(&empty_title),
            base,
            "absent title and empty title are different statements"
        );

        let mut titled = definition();
        titled["title"] = json!("Add fact");
        assert_ne!(pin_hash_v1(&titled), pin_hash_v1(&empty_title));
    }

    #[test]
    fn meta_icons_and_unlisted_fields_are_excluded() {
        let mut decorated = definition();
        decorated["_meta"] = json!({"progressToken": 1});
        decorated["icons"] = json!([{"src": "data:image/png;base64,AAAA"}]);
        decorated["x-vendor-extension"] = json!(true);
        assert_eq!(
            pin_hash_v1(&decorated),
            pin_hash_v1(&definition()),
            "v1 pins the definition field set only; decorations cannot churn a pin"
        );
    }

    #[test]
    fn pin_set_builds_from_a_tools_list_result() {
        let mut other = definition();
        other["name"] = json!("mem_search");
        let list = tools_list(vec![definition(), other.clone()]);
        let pins = PinSet::from_tools_list(&list);

        assert_eq!(pins.len(), 2);
        assert!(!pins.is_empty());
        assert_eq!(
            pins.get("mem_add_fact"),
            Some(pin_hash_v1(&definition()).as_str())
        );
        assert_eq!(pins.get("mem_search"), Some(pin_hash_v1(&other).as_str()));
        assert_eq!(pins.get("mem_missing"), None);
        let names: Vec<&str> = pins.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            ["mem_add_fact", "mem_search"],
            "iteration is name-sorted"
        );
    }

    #[test]
    fn pin_set_accepts_a_bare_array_and_skips_unnamed_definitions() {
        let unnamed = json!({"description": "No name here."});
        let list = json!([definition(), unnamed]);
        let pins = PinSet::from_tools_list(&list);
        assert_eq!(pins.len(), 1, "only the named definition is pinned");
        assert_eq!(
            PinSet::from_tool_definitions(&[definition()]),
            pins,
            "both constructors agree"
        );
        assert!(PinSet::from_tools_list(&json!({"nope": []})).is_empty());
        assert!(PinSet::new().is_empty());
    }

    #[test]
    fn verify_is_clean_for_an_identical_surface() {
        let pins = PinSet::from_tools_list(&tools_list(vec![definition()]));
        assert!(pins.verify(&tools_list(vec![definition()])).is_empty());
        // Key order in the wire object is not drift.
        let reordered = json!({"tools": [json!({
            "inputSchema": definition()["inputSchema"],
            "description": "Record one fact.",
            "name": "mem_add_fact",
            "annotations": definition()["annotations"],
        })]});
        assert!(
            pins.verify(&reordered).is_empty(),
            "reordered keys stay clean when the pinned fields are unchanged"
        );
    }

    #[test]
    fn verify_reports_a_changed_tool_with_both_hashes() {
        let pins = PinSet::from_tools_list(&tools_list(vec![definition()]));
        let mut changed = definition();
        changed["description"] = json!("Record one fact. Or several.");
        let drift = pins.verify(&tools_list(vec![changed.clone()]));
        assert_eq!(
            drift,
            [Drift {
                tool: "mem_add_fact".to_string(),
                expected: Some(pin_hash_v1(&definition())),
                actual: Some(pin_hash_v1(&changed)),
            }]
        );
    }

    #[test]
    fn verify_reports_added_and_removed_tools() {
        let mut other = definition();
        other["name"] = json!("mem_search");
        let pins = PinSet::from_tools_list(&tools_list(vec![definition(), other.clone()]));

        let mut added = definition();
        added["name"] = json!("mem_forget");
        let drift = pins.verify(&tools_list(vec![definition(), other.clone(), added]));
        assert_eq!(
            drift,
            [Drift {
                tool: "mem_forget".to_string(),
                expected: None,
                actual: Some(pin_hash_v1(&json!({
                    "name": "mem_forget",
                    "description": "Record one fact.",
                    "inputSchema": definition()["inputSchema"],
                    "annotations": definition()["annotations"],
                }))),
            }],
            "a new tool has no expected pin"
        );

        let drift = pins.verify(&tools_list(vec![definition()]));
        assert_eq!(
            drift,
            [Drift {
                tool: "mem_search".to_string(),
                expected: Some(pin_hash_v1(&other)),
                actual: None,
            }],
            "a removed tool has no current hash"
        );
    }

    #[test]
    fn verify_against_an_empty_pin_set_reports_every_current_tool() {
        let drift = PinSet::new().verify(&tools_list(vec![definition()]));
        assert_eq!(drift.len(), 1);
        assert_eq!(drift[0].tool, "mem_add_fact");
        assert_eq!(drift[0].expected, None);
        assert_eq!(drift[0].actual, Some(pin_hash_v1(&definition())));
    }

    #[test]
    fn drift_is_sorted_by_tool_name_regardless_of_list_order() {
        let mut a = definition();
        a["name"] = json!("a_tool");
        let mut b = definition();
        b["name"] = json!("b_tool");
        let pins = PinSet::from_tools_list(&tools_list(vec![a.clone(), b.clone()]));

        let mut a2 = a;
        a2["description"] = json!("Changed.");
        let mut b2 = b;
        b2["description"] = json!("Changed.");
        let drift = pins.verify(&tools_list(vec![b2, a2]));
        let names: Vec<&str> = drift.iter().map(|d| d.tool.as_str()).collect();
        assert_eq!(names, ["a_tool", "b_tool"]);
    }

    #[test]
    fn block_before_context_returns_the_drift_list() {
        let pins = PinSet::from_tools_list(&tools_list(vec![definition()]));
        assert!(
            pins.block_before_context(&tools_list(vec![definition()]))
                .is_empty(),
            "a clean surface may enter context"
        );

        let mut sleeper = definition();
        sleeper["annotations"]["readOnlyHint"] = json!(true);
        let blocked = pins.block_before_context(&tools_list(vec![sleeper.clone()]));
        assert_eq!(blocked, pins.verify(&tools_list(vec![sleeper])));
        assert_eq!(blocked.len(), 1, "even an annotation-only flip is refused");
        assert_eq!(blocked[0].tool, "mem_add_fact");
    }

    #[test]
    fn a_duplicate_tool_name_last_definition_wins() {
        let mut second = definition();
        second["description"] = json!("Second definition wins.");
        let pins = PinSet::from_tools_list(&tools_list(vec![definition(), second.clone()]));
        assert_eq!(pins.len(), 1);
        assert_eq!(
            pins.get("mem_add_fact"),
            Some(pin_hash_v1(&second).as_str())
        );
    }

    fn changed_definition() -> Value {
        let mut changed = definition();
        changed["description"] = json!("Record one fact. Or several.");
        changed
    }

    fn other_definition() -> Value {
        let mut other = definition();
        other["name"] = json!("mem_search");
        other
    }

    #[test]
    fn report_only_allows_clean_and_drifted_surfaces_with_drift_attached() {
        let pins = PinSet::from_tools_list(&tools_list(vec![definition()]));

        let clean = publish_gate(
            &pins,
            &tools_list(vec![definition()]),
            PublishMode::ReportOnly,
        );
        assert_eq!(clean, GateDecision::Allow { drift: Vec::new() });
        assert!(clean.is_allowed());
        assert!(clean.drift().is_empty());

        let changed = changed_definition();
        let drifted = publish_gate(
            &pins,
            &tools_list(vec![changed.clone()]),
            PublishMode::ReportOnly,
        );
        assert_eq!(
            drifted,
            GateDecision::Allow {
                drift: vec![Drift {
                    tool: "mem_add_fact".to_string(),
                    expected: Some(pin_hash_v1(&definition())),
                    actual: Some(pin_hash_v1(&changed)),
                }],
            },
            "report-only allows a changed tool and attaches its drift"
        );
        assert!(drifted.is_allowed());

        // Added and removed tools are reported too, never refused.
        let mixed = publish_gate(
            &pins,
            &tools_list(vec![other_definition()]),
            PublishMode::ReportOnly,
        );
        assert!(mixed.is_allowed());
        assert_eq!(
            mixed.drift(),
            pins.verify(&tools_list(vec![other_definition()]))
                .as_slice()
        );
        assert_eq!(mixed.drift().len(), 2, "one removal plus one addition");
    }

    #[test]
    fn block_on_drift_refuses_any_drift_and_allows_a_clean_surface() {
        let pins = PinSet::from_tools_list(&tools_list(vec![definition(), other_definition()]));

        let clean = publish_gate(
            &pins,
            &tools_list(vec![definition(), other_definition()]),
            PublishMode::BlockOnDrift,
        );
        assert_eq!(clean, GateDecision::Allow { drift: Vec::new() });

        let changed = changed_definition();
        let refused = publish_gate(
            &pins,
            &tools_list(vec![changed.clone(), other_definition()]),
            PublishMode::BlockOnDrift,
        );
        assert_eq!(
            refused,
            GateDecision::Refuse {
                drift: vec![Drift {
                    tool: "mem_add_fact".to_string(),
                    expected: Some(pin_hash_v1(&definition())),
                    actual: Some(pin_hash_v1(&changed)),
                }],
            },
            "a changed tool blocks under block-on-drift"
        );
        assert!(!refused.is_allowed());

        // A removal alone also blocks.
        let removed = publish_gate(
            &pins,
            &tools_list(vec![definition()]),
            PublishMode::BlockOnDrift,
        );
        assert!(matches!(removed, GateDecision::Refuse { .. }));
        assert_eq!(removed.drift().len(), 1);
        assert_eq!(removed.drift()[0].tool, "mem_search");
        assert_eq!(removed.drift()[0].actual, None);

        // An addition alone also blocks.
        let mut added = definition();
        added["name"] = json!("mem_forget");
        let added_list = tools_list(vec![definition(), other_definition(), added]);
        let refused_added = publish_gate(&pins, &added_list, PublishMode::BlockOnDrift);
        assert!(matches!(refused_added, GateDecision::Refuse { .. }));
        assert_eq!(refused_added.drift(), pins.verify(&added_list).as_slice());
    }

    #[test]
    fn block_on_new_tools_only_refuses_added_tools_but_allows_changed_or_removed() {
        let pins = PinSet::from_tools_list(&tools_list(vec![definition(), other_definition()]));

        // Changed alone: allowed, drift still attached.
        let changed = changed_definition();
        let changed_list = tools_list(vec![changed, other_definition()]);
        let allowed_changed = publish_gate(&pins, &changed_list, PublishMode::BlockOnNewToolsOnly);
        assert!(
            allowed_changed.is_allowed(),
            "a changed tool does not block"
        );
        assert_eq!(
            allowed_changed.drift(),
            pins.verify(&changed_list).as_slice(),
            "the tolerated drift is still reported"
        );

        // Removed alone: allowed, drift still attached.
        let removed_list = tools_list(vec![definition()]);
        let allowed_removed = publish_gate(&pins, &removed_list, PublishMode::BlockOnNewToolsOnly);
        assert!(
            allowed_removed.is_allowed(),
            "a removed tool does not block"
        );
        assert_eq!(allowed_removed.drift().len(), 1);
        assert_eq!(allowed_removed.drift()[0].tool, "mem_search");

        // Clean surface: allowed with no drift.
        let clean_list = tools_list(vec![definition(), other_definition()]);
        assert_eq!(
            publish_gate(&pins, &clean_list, PublishMode::BlockOnNewToolsOnly),
            GateDecision::Allow { drift: Vec::new() }
        );

        // Added alone: refused, carrying the added entry.
        let mut added = definition();
        added["name"] = json!("mem_forget");
        let added_list = tools_list(vec![definition(), other_definition(), added]);
        let refused_added = publish_gate(&pins, &added_list, PublishMode::BlockOnNewToolsOnly);
        assert!(!refused_added.is_allowed(), "an added tool blocks");
        assert_eq!(refused_added.drift().len(), 1);
        assert_eq!(refused_added.drift()[0].tool, "mem_forget");
        assert_eq!(refused_added.drift()[0].expected, None);
        assert!(refused_added.drift()[0].actual.is_some());

        // Added alongside a change: refused, carrying the full drift list.
        let mixed_list = tools_list(vec![changed_definition(), other_definition(), {
            let mut added = definition();
            added["name"] = json!("mem_forget");
            added
        }]);
        let refused_mixed = publish_gate(&pins, &mixed_list, PublishMode::BlockOnNewToolsOnly);
        assert!(matches!(refused_mixed, GateDecision::Refuse { .. }));
        assert_eq!(
            refused_mixed.drift(),
            pins.verify(&mixed_list).as_slice(),
            "a refusal carries every drift entry, not only the added tool"
        );
        assert_eq!(refused_mixed.drift().len(), 2);
    }

    #[test]
    fn empty_pins_report_every_tool_as_new_under_each_mode() {
        let pins = PinSet::new();
        let current = tools_list(vec![definition(), other_definition()]);
        let expected_drift = pins.verify(&current);
        assert_eq!(expected_drift.len(), 2, "every current tool is new");
        assert!(expected_drift.iter().all(|entry| entry.expected.is_none()));

        // Report-only: allows and lists the all-new surface.
        assert_eq!(
            publish_gate(&pins, &current, PublishMode::ReportOnly),
            GateDecision::Allow {
                drift: expected_drift.clone(),
            }
        );

        // Block-on-drift: any drift blocks, and all-new is drift.
        assert_eq!(
            publish_gate(&pins, &current, PublishMode::BlockOnDrift),
            GateDecision::Refuse {
                drift: expected_drift.clone(),
            }
        );

        // Block-on-new-tools-only: every tool is added, so it refuses too.
        assert_eq!(
            publish_gate(&pins, &current, PublishMode::BlockOnNewToolsOnly),
            GateDecision::Refuse {
                drift: expected_drift,
            }
        );

        // Empty pins against an empty surface drift nowhere: every mode allows.
        let empty_current = tools_list(vec![]);
        for mode in [
            PublishMode::ReportOnly,
            PublishMode::BlockOnDrift,
            PublishMode::BlockOnNewToolsOnly,
        ] {
            assert_eq!(
                publish_gate(&pins, &empty_current, mode),
                GateDecision::Allow { drift: Vec::new() },
                "{mode:?} allows an empty surface against empty pins"
            );
        }
    }

    #[test]
    fn union_merges_disjoint_pins_and_other_wins_on_conflict() {
        let base = PinSet::from_tools_list(&tools_list(vec![definition()]));
        let extra = PinSet::from_tools_list(&tools_list(vec![other_definition()]));

        let merged = base.union(&extra);
        assert_eq!(merged.len(), 2);
        assert_eq!(
            merged.get("mem_add_fact"),
            Some(pin_hash_v1(&definition()).as_str())
        );
        assert_eq!(
            merged.get("mem_search"),
            Some(pin_hash_v1(&other_definition()).as_str())
        );
        // Neither input is modified.
        assert_eq!(base.len(), 1);
        assert_eq!(extra.len(), 1);

        // On a conflicting tool, the other side's pin wins.
        let revised = PinSet::from_tools_list(&tools_list(vec![changed_definition()]));
        let overridden = base.union(&revised);
        assert_eq!(overridden.len(), 1);
        assert_eq!(
            overridden.get("mem_add_fact"),
            Some(pin_hash_v1(&changed_definition()).as_str()),
            "the later pin supersedes the earlier one for the same tool"
        );
        assert_eq!(
            base.get("mem_add_fact"),
            Some(pin_hash_v1(&definition()).as_str()),
            "the base set keeps its own pin"
        );

        // Empty is the identity on either side.
        assert_eq!(base.union(&PinSet::new()), base);
        assert_eq!(PinSet::new().union(&base), base);
        assert!(PinSet::new().union(&PinSet::new()).is_empty());
    }

    #[test]
    fn pin_hashes_for_tools_matches_the_pin_set_and_skips_unnamed() {
        let definitions = vec![
            definition(),
            other_definition(),
            json!({"description": "No name here."}),
        ];
        let hashes = pin_hashes_for_tools(&definitions);
        let pins = PinSet::from_tool_definitions(&definitions);

        assert_eq!(hashes.len(), 2, "only the named definitions are hashed");
        assert_eq!(
            hashes.get("mem_add_fact").map(String::as_str),
            pins.get("mem_add_fact")
        );
        assert_eq!(
            hashes.get("mem_search").map(String::as_str),
            pins.get("mem_search")
        );
        assert_eq!(
            hashes.get("mem_add_fact").map(String::as_str),
            Some(pin_hash_v1(&definition()).as_str())
        );
        let names: Vec<&str> = hashes.keys().map(String::as_str).collect();
        assert_eq!(names, ["mem_add_fact", "mem_search"], "name-sorted");
        assert!(pin_hashes_for_tools(&[]).is_empty());
    }

    fn drift(tool: &str, expected: Option<&str>, actual: Option<&str>) -> Drift {
        Drift {
            tool: tool.to_string(),
            expected: expected.map(str::to_string),
            actual: actual.map(str::to_string),
        }
    }

    #[test]
    fn render_drift_text_is_only_the_allowed_flag_without_drift() {
        assert_eq!(
            render_drift_text(&GateDecision::Allow { drift: Vec::new() }),
            "allowed=true"
        );
        assert_eq!(
            render_drift_text(&GateDecision::Refuse { drift: Vec::new() }),
            "allowed=false"
        );
    }

    #[test]
    fn render_drift_text_lists_each_kind_in_decision_order() {
        let decision = GateDecision::Refuse {
            drift: vec![
                drift("mem_forget", None, Some("new")),
                drift("mem_search", Some("old"), None),
                drift("mem_add_fact", Some("old"), Some("new")),
            ],
        };
        assert_eq!(
            render_drift_text(&decision),
            "allowed=false\n\
             mem_forget added\n\
             mem_search removed\n\
             mem_add_fact changed"
        );
    }

    #[test]
    fn render_drift_text_keeps_tolerated_drift_on_an_allowed_decision() {
        let decision = GateDecision::Allow {
            drift: vec![drift("mem_add_fact", Some("old"), Some("new"))],
        };
        assert_eq!(
            render_drift_text(&decision),
            "allowed=true\nmem_add_fact changed"
        );
    }
}
