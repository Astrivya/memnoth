//! Wave-6 MC-48 — docker import plan core: a code-generated tools manifest
//! becomes an import plan.
//!
//! The manifest is the contract a generated image is imported under: the
//! `image` name, the `digest` it is pinned to, and the `tools` that image
//! carries. [`plan`] is a pure function of that manifest — no container
//! runtime is invoked, no files are read, and no network is touched — so
//! the native path needs no Docker at all. Planning is the decision;
//! importing is a separate step that consumes this receipt.
//!
//! `plan_ok` is true only when the digest is pinned: exactly 64 hex
//! characters, optionally carrying a `sha256:` prefix. A named reference
//! such as `latest`, a short or non-hex digest, or an empty digest is
//! unpinned and is refused by name rather than planned — a mutable name
//! cannot prove which bytes will be imported.
//!
//! Tools are listed sorted in every receipt, refused ones included, so a
//! refusal never hides what the manifest offered. An empty tools list is
//! honest: the status is `empty`, the count is zero, and `plan_ok` is
//! false because there is nothing to import.
//!
//! This module is self-contained (`anyhow`/`serde_json` only) so it can
//! be included by path from `tests/docker_import_plan.rs` before any CLI
//! wiring lands. The parent owns the `pub mod docker_import_plan;` line
//! in `src/lib.rs`.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Receipt schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-docker-import-plan/1";

/// Overall status: digest pinned, tools present, plan may proceed.
pub const STATUS_PLANNED: &str = "planned";
/// Overall status: the manifest was refused (blank image or unpinned digest).
pub const STATUS_REFUSED: &str = "refused";
/// Overall status: digest pinned but the manifest lists no tools.
pub const STATUS_EMPTY: &str = "empty";

/// A code-generated tools manifest: one image, its pinned digest, and the
/// tools that image carries.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Manifest {
    /// Image name the tools are imported from. Blank refuses the plan.
    pub image: String,
    /// Digest the image is pinned to. Pinned means exactly 64 hex
    /// characters, optionally prefixed with `sha256:`.
    pub digest: String,
    /// Tool names carried by the image, listed sorted in the receipt.
    pub tools: Vec<String>,
}

/// The normalized pinned digest: the 64 hex characters, lowercased, with
/// any `sha256:` prefix removed. `None` when `digest` is unpinned.
fn pinned_digest_hex(digest: &str) -> Option<String> {
    let trimmed = digest.trim();
    let hex_part = match trimmed
        .get(..7)
        .filter(|prefix| prefix.eq_ignore_ascii_case("sha256:"))
    {
        Some(_) => &trimmed[7..],
        None => trimmed,
    };
    if hex_part.len() == 64 && hex_part.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Some(hex_part.to_ascii_lowercase())
    } else {
        None
    }
}

/// True exactly when `digest` is a pinned 64-hex digest, optionally
/// carrying a `sha256:` prefix. Named, short, long, non-hex, and empty
/// digests are all unpinned.
pub fn is_pinned_digest(digest: &str) -> bool {
    pinned_digest_hex(digest).is_some()
}

/// Plan the import of `manifest`.
///
/// `plan_ok` requires all of: a non-blank `image`, a digest pinned to 64
/// hex characters, and at least one tool. An unpinned digest — a named
/// reference, a short or non-hex digest, or an empty one — is refused:
/// the status is `refused`, `pinned` is false, and the reason says so.
/// A pinned manifest with no tools is `empty`, not planned: the tools
/// list is honestly empty and nothing claims there is something to
/// import. Tool names are trimmed, blank entries name no tool and are
/// dropped, and the survivors are listed sorted in every receipt.
pub fn plan(manifest: &Manifest) -> Value {
    let image = manifest.image.trim().to_string();
    let digest = manifest.digest.trim().to_string();
    let pinned_hex = pinned_digest_hex(&digest);
    let pinned = pinned_hex.is_some();

    let mut tools: Vec<String> = manifest
        .tools
        .iter()
        .map(|tool| tool.trim().to_string())
        .filter(|tool| !tool.is_empty())
        .collect();
    tools.sort();
    let tool_count = tools.len();
    let empty = tool_count == 0;

    let (status, plan_ok, reason): (&str, bool, &str) = if image.is_empty() {
        (
            STATUS_REFUSED,
            false,
            "image is blank; an import plan needs an image name",
        )
    } else if !pinned {
        (
            STATUS_REFUSED,
            false,
            "digest is not pinned to a 64-hex digest; unpinned named references are refused",
        )
    } else if empty {
        (
            STATUS_EMPTY,
            false,
            "manifest lists no tools; nothing to import",
        )
    } else {
        (
            STATUS_PLANNED,
            true,
            "digest pinned and tools listed sorted; the native import path requires no container runtime",
        )
    };

    let steps: Vec<&str> = if plan_ok {
        vec![
            "verify pinned digest",
            "import listed tools on the native path",
            "emit import receipt",
        ]
    } else {
        Vec::new()
    };

    json!({
        "schema": SCHEMA,
        "status": status,
        "verdict": status,
        "plan_ok": plan_ok,
        "ok": plan_ok,
        "pinned": pinned,
        "digest_pinned": pinned,
        "pinned_digest": pinned_hex,
        "refused": status == STATUS_REFUSED,
        "empty": empty,
        "has_tools": !empty,
        "image": image,
        "digest": digest,
        "tools": tools,
        "tool_count": tool_count,
        "steps": steps,
        "reason": reason,
    })
}

/// CLI-shaped entry point: read a JSON object with `image`, `digest`,
/// and `tools`, and return the [`plan`] receipt.
///
/// Missing or wrongly typed `image`/`digest` fields and non-string or
/// blank tool entries are errors. A present but unpinned digest is
/// well-formed input and yields the refused receipt (`plan_ok: false`),
/// not an error. An absent `tools` field means an empty list, planned
/// honestly as `empty`.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("a docker import plan call needs a JSON object");
    }
    let image = string_field(args, "image")?;
    let digest = string_field(args, "digest")?;
    let tools = string_list(args, "tools")?;
    Ok(plan(&Manifest {
        image,
        digest,
        tools,
    }))
}

/// A required string field: missing is an error, never a default a caller
/// could mistake for a real value.
fn string_field(args: &Value, key: &str) -> Result<String> {
    match args.get(key) {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => bail!("`{key}` must be a string"),
        None => Err(anyhow!("`{key}` is required for this call")),
    }
}

/// A string-list field: absent means empty, present must be an array of
/// non-blank strings. A non-string or blank entry is an error rather
/// than a silent drop.
fn string_list(args: &Value, key: &str) -> Result<Vec<String>> {
    match args.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(rows)) => {
            let mut out = Vec::with_capacity(rows.len());
            for (index, row) in rows.iter().enumerate() {
                let text = row
                    .as_str()
                    .ok_or_else(|| anyhow!("`{key}[{index}]` must be a string"))?;
                if text.trim().is_empty() {
                    bail!("`{key}[{index}]` must not be blank");
                }
                out.push(text.to_string());
            }
            Ok(out)
        }
        Some(_) => bail!("`{key}` must be an array of strings"),
    }
}
