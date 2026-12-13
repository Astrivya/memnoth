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
//! context, so a non-empty result means "do not serve this surface". This
//! module is the pure core only — it performs no I/O and wires no
//! enforcement; connecting, storing, and refusing live elsewhere.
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
}
