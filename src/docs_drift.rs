//! Wave-6 F162 — documentation drift: single-source docs, mirror parity, docs vs code.
//!
//! One claim, one code reference. A [`DocClaim`] records, in `path`, what the
//! documentation says in `claim`, anchored to the code it describes in
//! `code_ref`. [`check`] compares each claim against the current text at its
//! code reference, supplied as `(code_ref, text)` pairs, and reports every
//! drifted claim by name: a claim whose code reference is missing, or whose
//! current code text differs from the documented claim.
//!
//! The same claim may be mirrored at several paths — the single source and
//! its mirrors. Each occurrence is checked at its own path, so a mirror that
//! drifted is named while the clean source is not held against it. The result
//! is a receipt a CI gate can fail on, instead of stale prose passing.
//!
//! The module is self-contained — it depends only on `anyhow` and
//! `serde_json` and names no other module — so it can be compiled on its own
//! or pulled into a test directly with `#[path]`. It does no I/O: the caller
//! reads the files and hands the texts in as values.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-docs-drift/1";

/// One documented claim, anchored to the code it describes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocClaim {
    /// The documentation path the claim appears in — the single source, or
    /// one mirror of it.
    pub path: String,
    /// What the documentation says, verbatim. This is the name a drifted
    /// claim is reported under.
    pub claim: String,
    /// The code reference the claim describes. [`check`] looks the current
    /// code text up under this reference.
    pub code_ref: String,
}

impl DocClaim {
    /// Build a claim from its path, documented text and code reference.
    pub fn new(
        path: impl Into<String>,
        claim: impl Into<String>,
        code_ref: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            claim: claim.into(),
            code_ref: code_ref.into(),
        }
    }
}

/// Compare documented claims against the current code text at each reference.
///
/// `code` supplies the current text as `(code_ref, text)` pairs; the first
/// pair naming a reference wins. A claim drifts when its `code_ref` has no
/// pair (`missing_code_ref`) or when that pair's text differs from the
/// documented `claim` (`text_differs`). Comparison is exact: a mirror that
/// rewords the claim has drifted, however close the wording looks.
///
/// The receipt names every drifted claim under `drifted_claims` and carries
/// one `drift` row per drifted occurrence with its `path`, `claim`,
/// `code_ref`, `reason`, the `documented` text and the `actual` code text
/// (`null` when the reference is missing). `clean` is true only when no
/// claim drifted.
pub fn check(claims: &[DocClaim], code: &[(String, String)]) -> Value {
    let mut drift = Vec::new();
    let mut drifted_claims = Vec::new();
    for claim in claims {
        let actual = code
            .iter()
            .find(|(code_ref, _)| code_ref == &claim.code_ref)
            .map(|(_, text)| text.as_str());
        let reason = match actual {
            None => Some("missing_code_ref"),
            Some(text) if text != claim.claim.as_str() => Some("text_differs"),
            Some(_) => None,
        };
        if let Some(reason) = reason {
            drifted_claims.push(claim.claim.clone());
            drift.push(json!({
                "path": claim.path,
                "claim": claim.claim,
                "code_ref": claim.code_ref,
                "reason": reason,
                "documented": claim.claim,
                "actual": actual,
            }));
        }
    }

    json!({
        "kind": "docs_drift",
        "schema": SCHEMA,
        "checked": claims.len(),
        "drifted": drift.len(),
        "clean": drift.is_empty(),
        "drifted_claims": drifted_claims,
        "drift": drift,
    })
}

/// CLI-shaped entry point: read claims and current code text from a JSON
/// object and return the [`check`] receipt.
///
/// Input is an object with two optional fields:
///
/// * `claims` — an array of `{"path": "...", "claim": "...", "code_ref": "..."}`
///   objects. Every field is required and must be a string.
/// * `code` — the current code text, either an array of
///   `[code_ref, text]` string pairs or an object mapping each `code_ref`
///   to its current text.
///
/// Errors on malformed input, so a bad call can never be mistaken for a
/// healthy, empty check.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        return Err(anyhow!("docs_drift arguments must be a JSON object"));
    }

    let mut claims = Vec::new();
    if let Some(raw_claims) = args.get("claims") {
        let raw_claims = raw_claims
            .as_array()
            .ok_or_else(|| anyhow!("'claims' must be an array"))?;
        for raw_claim in raw_claims {
            claims.push(claim_from_value(raw_claim)?);
        }
    }

    let code = match args.get("code") {
        Some(raw_code) => code_from_value(raw_code)?,
        None => Vec::new(),
    };

    Ok(check(&claims, &code))
}

fn claim_from_value(value: &Value) -> Result<DocClaim> {
    Ok(DocClaim::new(
        string_field(value, "path")?,
        string_field(value, "claim")?,
        string_field(value, "code_ref")?,
    ))
}

fn string_field(value: &Value, field: &str) -> Result<String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| anyhow!("each claim needs a '{field}' string"))
}

fn code_from_value(value: &Value) -> Result<Vec<(String, String)>> {
    if let Some(pairs) = value.as_array() {
        let mut code = Vec::with_capacity(pairs.len());
        for pair in pairs {
            let pair = pair
                .as_array()
                .filter(|pair| pair.len() == 2)
                .ok_or_else(|| anyhow!("each 'code' entry must be a [code_ref, text] pair"))?;
            let code_ref = pair[0]
                .as_str()
                .ok_or_else(|| anyhow!("each 'code' entry must be a [code_ref, text] pair"))?;
            let text = pair[1]
                .as_str()
                .ok_or_else(|| anyhow!("each 'code' entry must be a [code_ref, text] pair"))?;
            code.push((code_ref.to_string(), text.to_string()));
        }
        return Ok(code);
    }
    if let Some(map) = value.as_object() {
        let mut code = Vec::with_capacity(map.len());
        for (code_ref, text) in map {
            let text = text
                .as_str()
                .ok_or_else(|| anyhow!("each 'code' text must be a string"))?;
            code.push((code_ref.clone(), text.to_string()));
        }
        return Ok(code);
    }
    Err(anyhow!(
        "'code' must be an array of [code_ref, text] pairs or an object mapping code_ref to text"
    ))
}
