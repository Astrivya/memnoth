//! Wave-6 F75 — docs as an MCP surface: public pages served, private pages absent.
//!
//! A public page such as `pricing.md` is part of the published surface and
//! [`serve`] returns its body. A private page is not hidden behind an error
//! that names it: [`serve`] returns `None`, exactly as it does for a path
//! that was never registered, and [`list`] omits the private path entirely.
//! Hidden therefore never means leaked — neither the body nor the existence
//! of a private page is revealed, so the private door is unreachable through
//! this surface, by guessing a path or by listing first.
//!
//! Matching is exact: no trimming, case folding or prefix expansion, so a
//! padded or differently cased path cannot reach a page it did not name.
//! The module is pure (no files, no network, no clock) and self-contained
//! on `anyhow` and `serde_json`, so a test can include it by path before it
//! is wired into `lib.rs`.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Receipt schema tag written into every response this module emits.
pub const SCHEMA: &str = "mn-docs-mcp/1";

/// One documentation page and whether it belongs to the public surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocPage {
    /// Page identifier, matched exactly (e.g. `pricing.md`).
    pub path: String,
    /// Only public pages are served or listed; private pages behave as absent.
    pub public: bool,
    /// Page body. Returned by [`serve`] only when `public` is true.
    pub body: String,
}

impl DocPage {
    /// Read a [`DocPage`] from a JSON object with `path`, `public` and `body`
    /// fields. Missing or wrongly typed fields are an error, never a default:
    /// a page whose visibility cannot be read must not be treated as public.
    pub fn from_value(value: &Value) -> Result<Self> {
        let path = value
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("page.path must be a string"))?
            .to_string();
        let public = value
            .get("public")
            .and_then(Value::as_bool)
            .ok_or_else(|| anyhow!("page.public must be a boolean"))?;
        let body = value
            .get("body")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("page.body must be a string"))?
            .to_string();
        Ok(Self { path, public, body })
    }
}

/// Serve the body of the public page named `path`.
///
/// Returns `Some(body)` only for a public page. A private page and a path
/// that matches nothing both return `None`, indistinguishably: the caller
/// learns nothing about whether a private page exists at that path.
pub fn serve(pages: &[DocPage], path: &str) -> Option<String> {
    pages
        .iter()
        .find(|page| page.public && page.path == path)
        .map(|page| page.body.clone())
}

/// List the paths of the public pages, in the order supplied.
///
/// Private paths are omitted entirely — not redacted, not counted — so a
/// listing cannot be used to discover that a private page exists.
pub fn list(pages: &[DocPage]) -> Vec<String> {
    pages
        .iter()
        .filter(|page| page.public)
        .map(|page| page.path.clone())
        .collect()
}

/// Parse the `pages` array from a request object.
fn parse_pages(args: &Value) -> Result<Vec<DocPage>> {
    let raw = args
        .get("pages")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'pages' array"))?;
    raw.iter().map(DocPage::from_value).collect()
}

/// MCP-shaped entry point: serve one page, or list the public surface.
///
/// Accepted shapes are `{"pages": [...], "path": "pricing.md"}` to serve and
/// `{"action": "list", "pages": [...]}` to list; an explicit
/// `"action": "serve"` names the first form. A private path and a missing
/// path yield the same `not_found` receipt (no body, no visibility flag),
/// differing only in echoing back the path the caller itself supplied.
pub fn run(args: &Value) -> Result<Value> {
    let pages = parse_pages(args)?;
    let action = args.get("action").and_then(Value::as_str);
    match action {
        Some("list") => {
            let paths = list(&pages);
            let count = paths.len();
            Ok(json!({
                "schema": SCHEMA,
                "action": "list",
                "status": "ok",
                "paths": paths,
                "count": count,
            }))
        }
        Some("serve") | None => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("missing 'path' string"))?;
            match serve(&pages, path) {
                Some(body) => Ok(json!({
                    "schema": SCHEMA,
                    "action": "serve",
                    "status": "ok",
                    "found": true,
                    "path": path,
                    "body": body,
                })),
                None => Ok(json!({
                    "schema": SCHEMA,
                    "action": "serve",
                    "status": "not_found",
                    "found": false,
                    "path": path,
                    "body": null,
                    "reason": "not_found",
                })),
            }
        }
        Some(other) => Err(anyhow!("unknown docs-mcp action '{other}'")),
    }
}
