//! Wave-6 F77 template gallery: named bodies with `{{name}}` placeholders.
//!
//! A [`Template`] is a reusable text body. [`instantiate`] fills each
//! placeholder from a caller-supplied variable list in a single pass over the
//! original body, so a substituted value is never re-scanned for further
//! placeholders. A placeholder whose name has no supplied value is left
//! exactly as written — visible to the reader, never replaced with invented
//! text.
//!
//! [`forks`] reports which gallery templates have been instantiated at least
//! twice: a template used again is a forked starting point, and the gallery
//! can surface it for review. [`run`] is the JSON-shaped receipt entry point
//! over the same pure functions; no input value is coerced and no template is
//! invented when an id is unknown.

use anyhow::{Result, anyhow, bail};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-template-gallery/1";

/// One reusable template: an id and the body text with `{{name}}`
/// placeholders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    /// Gallery identifier other records refer to, e.g. a fork list.
    pub id: String,
    /// Body text, placeholders written as `{{name}}`.
    pub body: String,
}

impl Template {
    /// Build a template from an id and a body, kept verbatim.
    pub fn new(id: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            body: body.into(),
        }
    }
}

/// Substitute `{{name}}` placeholders in `t.body` from `vars`.
///
/// The name inside the braces is trimmed before lookup, so `{{ name }}` reads
/// variable `name`; a value is inserted verbatim and is not re-scanned. When
/// a name repeats in `vars`, the first value wins. A placeholder with no
/// matching variable — and an empty or unclosed placeholder — is left exactly
/// as written: missing input stays visible, never invented.
pub fn instantiate(t: &Template, vars: &[(String, String)]) -> String {
    render(t, vars).0
}

/// List the ids of templates in `templates` instantiated at least twice.
///
/// `used` holds one entry per past instantiation, naming the template id
/// used. Only ids present in the gallery can be listed, each at most once,
/// in gallery order; an id used once, or never, is not a fork.
pub fn forks(templates: &[Template], used: &[String]) -> Vec<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for id in used {
        *counts.entry(id.as_str()).or_insert(0) += 1;
    }
    let mut listed: Vec<String> = Vec::new();
    for template in templates {
        if listed.contains(&template.id) {
            continue;
        }
        if counts.get(template.id.as_str()).copied().unwrap_or(0) >= 2 {
            listed.push(template.id.clone());
        }
    }
    listed
}

/// One pass over the body: render it and collect, in first-seen order, the
/// names that were left visible for lack of a value.
fn render(t: &Template, vars: &[(String, String)]) -> (String, Vec<String>) {
    let mut out = String::with_capacity(t.body.len());
    let mut missing: Vec<String> = Vec::new();
    let mut rest = t.body.as_str();
    loop {
        let Some(start) = rest.find("{{") else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            break;
        };
        let segment_end = start + 2 + end + 2;
        let name = after[..end].trim();
        if name.is_empty() {
            out.push_str(&rest[start..segment_end]);
        } else if let Some((_, value)) = vars.iter().find(|(key, _)| key == name) {
            out.push_str(value);
        } else {
            out.push_str(&rest[start..segment_end]);
            if !missing.iter().any(|seen| seen == name) {
                missing.push(name.to_string());
            }
        }
        rest = &rest[segment_end..];
    }
    (out, missing)
}

/// The operations a receipt call can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    /// Render one template with the supplied variables.
    Instantiate,
    /// List gallery templates instantiated at least twice.
    Forks,
}

impl Action {
    /// The stable wire label used in receipts.
    const fn as_str(self) -> &'static str {
        match self {
            Action::Instantiate => "instantiate",
            Action::Forks => "forks",
        }
    }

    /// Parse a wire label. An unknown label is not guessed at.
    fn parse(label: &str) -> Option<Self> {
        match label {
            "instantiate" => Some(Action::Instantiate),
            "forks" => Some(Action::Forks),
            _ => None,
        }
    }
}

/// JSON-shaped entry point over [`instantiate`] and [`forks`].
///
/// Input is a JSON object:
///
/// - `action`: `instantiate` (default) or `forks`. Anything else is an error.
/// - `template`: `{id, body}` for `instantiate`; or `template_id` naming an
///   entry of `templates`. One of the two is required, and an unknown id is
///   an error rather than an invented template.
/// - `templates`: array of `{id, body}` gallery entries, used by `forks` and
///   by `template_id` lookup.
/// - `vars`: object mapping placeholder names to string values. A non-string
///   value is an error; nothing is coerced.
/// - `used`: array of template ids, one per past instantiation, for `forks`.
///
/// The `instantiate` receipt carries `id`, the `rendered` text, and
/// `missing`: the placeholder names left visible, in first-seen order. The
/// `forks` receipt carries `forks`, a `counts` object with every gallery
/// template's instantiation count, and `used_count`.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("a template-gallery call needs a JSON object");
    }
    let action_label = match input.get("action") {
        None | Some(Value::Null) => "instantiate",
        Some(Value::String(label)) => label.as_str(),
        Some(_) => bail!("`action` must be a string"),
    };
    let action = Action::parse(action_label)
        .ok_or_else(|| anyhow!("unknown template-gallery action `{action_label}`"))?;
    let templates = parse_templates(input)?;
    match action {
        Action::Instantiate => {
            let template = resolve_template(input, &templates)?;
            let vars = parse_vars(input)?;
            let (rendered, missing) = render(&template, &vars);
            Ok(json!({
                "schema": SCHEMA,
                "action": action.as_str(),
                "id": template.id,
                "rendered": rendered,
                "missing": missing,
            }))
        }
        Action::Forks => {
            let used = parse_used(input)?;
            let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
            for template in &templates {
                counts.entry(template.id.as_str()).or_insert(0);
            }
            for id in &used {
                if let Some(count) = counts.get_mut(id.as_str()) {
                    *count += 1;
                }
            }
            let mut count_map = Map::new();
            for (id, count) in &counts {
                count_map.insert((*id).to_string(), json!(count));
            }
            let fork_ids = forks(&templates, &used);
            Ok(json!({
                "schema": SCHEMA,
                "action": action.as_str(),
                "forks": fork_ids,
                "count": fork_ids.len(),
                "counts": Value::Object(count_map),
                "used_count": used.len(),
            }))
        }
    }
}

/// An optional string field; null and absent both mean "not supplied".
fn optional_str<'a>(obj: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => bail!("`{key}` must be a string"),
    }
}

/// Read the caller's gallery. An absent array means an empty gallery; a
/// malformed entry fails the call rather than being skipped silently.
fn parse_templates(input: &Value) -> Result<Vec<Template>> {
    let entries = match input.get("templates") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(entries)) => entries,
        Some(_) => bail!("`templates` must be an array"),
    };
    entries
        .iter()
        .map(|entry| {
            let id = optional_str(entry, "id")?
                .filter(|id| !id.is_empty())
                .ok_or_else(|| anyhow!("each template needs a non-empty string `id`"))?;
            let body = optional_str(entry, "body")?
                .ok_or_else(|| anyhow!("each template needs a string `body`"))?;
            Ok(Template {
                id: id.to_string(),
                body: body.to_string(),
            })
        })
        .collect()
}

/// The template to render: an inline `template` object, or `template_id`
/// looked up in the parsed gallery.
fn resolve_template(input: &Value, templates: &[Template]) -> Result<Template> {
    if let Some(inline) = input.get("template") {
        if inline.is_null() {
            // Fall through to the `template_id` lookup below.
        } else {
            let id = optional_str(inline, "id")?
                .filter(|id| !id.is_empty())
                .ok_or_else(|| anyhow!("`template` needs a non-empty string `id`"))?;
            let body = optional_str(inline, "body")?
                .ok_or_else(|| anyhow!("`template` needs a string `body`"))?;
            return Ok(Template {
                id: id.to_string(),
                body: body.to_string(),
            });
        }
    }
    let wanted = optional_str(input, "template_id")?
        .ok_or_else(|| anyhow!("instantiate needs a `template` object or a `template_id`"))?;
    templates
        .iter()
        .find(|template| template.id == wanted)
        .cloned()
        .ok_or_else(|| anyhow!("unknown template id `{wanted}`"))
}

/// Read `vars` as ordered name/value pairs. Every value must already be a
/// string; numbers and other types are refused, never coerced.
fn parse_vars(input: &Value) -> Result<Vec<(String, String)>> {
    let vars = match input.get("vars") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Object(vars)) => vars,
        Some(_) => bail!("`vars` must be an object of string values"),
    };
    let mut pairs = Vec::with_capacity(vars.len());
    for (name, value) in vars {
        let Value::String(text) = value else {
            bail!("`vars.{name}` must be a string");
        };
        pairs.push((name.clone(), text.clone()));
    }
    Ok(pairs)
}

/// Read `used`: one string template id per past instantiation.
fn parse_used(input: &Value) -> Result<Vec<String>> {
    let entries = match input.get("used") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(entries)) => entries,
        Some(_) => bail!("`used` must be an array of template ids"),
    };
    entries
        .iter()
        .map(|entry| match entry {
            Value::String(id) => Ok(id.clone()),
            _ => Err(anyhow!("`used` must be an array of template ids")),
        })
        .collect()
}
