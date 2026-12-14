//! Wave-6 MC-46 — embed generator core.
//!
//! A pure core that turns an [`EmbedSpec`] into the serialised embed config
//! for a host: the caller names a transport, a version and whether that
//! version is pinned, and [`emit`] builds the config string field by field
//! in a fixed order. No caller-supplied config text passes through — the
//! only bytes that can appear are the ones this module serialises — and the
//! cache is always written `off`.
//!
//! # Rules
//!
//! * `stdio` emits only when the version is pinned (`pinned=true`); an
//!   unpinned `stdio` spec is refused, naming the transport.
//! * `loopback` emits with `cache=off` and the named version.
//! * Any other transport is refused, naming the transport that was refused.
//!
//! The module is self-contained — it depends only on `anyhow` and
//! `serde_json` and names no other module — so it can be compiled on its own
//! or pulled into a test directly with `#[path]`.

use anyhow::anyhow;
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-embed-generator/1";

/// What to embed: a transport, the version to pin to it, and whether that
/// version is pinned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbedSpec {
    /// Transport the generated config names (`stdio` or `loopback`).
    pub transport: String,
    /// Version the config carries.
    pub version: String,
    /// Whether `version` is pinned. `stdio` embeds refuse to emit without it.
    pub pinned: bool,
}

impl EmbedSpec {
    /// Build a spec for `transport` at `version`, pinned or not.
    pub fn new(transport: impl Into<String>, version: impl Into<String>, pinned: bool) -> Self {
        Self {
            transport: transport.into(),
            version: version.into(),
            pinned,
        }
    }
}

/// Append one serialised field, separating fields with a single space.
fn push_field(config: &mut String, field: &str) {
    if !config.is_empty() {
        config.push(' ');
    }
    config.push_str(field);
}

/// Serialise `spec` into an embed config: `transport=<t> cache=off
/// version=<v>`, fields in that fixed order, cache always off.
///
/// `stdio` emits only when `spec.pinned` is true; an unpinned `stdio` spec
/// is refused, naming `stdio`. `loopback` emits as named. Any other
/// transport is refused, naming that transport.
pub fn emit(spec: &EmbedSpec) -> std::result::Result<String, String> {
    match spec.transport.as_str() {
        "stdio" if spec.pinned => {}
        "stdio" => {
            return Err(format!(
                "refused unpinned transport 'stdio': stdio embed requires a pinned version, \
                 but version '{}' is not pinned",
                spec.version
            ));
        }
        "loopback" => {}
        other => {
            return Err(format!(
                "refused unsupported transport '{other}': \
                 embed generator supports only 'stdio' and 'loopback'"
            ));
        }
    }
    let mut config = String::new();
    push_field(&mut config, &format!("transport={}", spec.transport));
    push_field(&mut config, "cache=off");
    push_field(&mut config, &format!("version={}", spec.version));
    Ok(config)
}

/// Core fingerprint of a serialised config: FNV-1a (64-bit) over its UTF-8
/// bytes, rendered as 16 lowercase hex digits.
///
/// FNV-1a starts from the offset basis `0xcbf29ce484222325`; each byte is
/// XORed into the hash, which is then multiplied by the FNV prime
/// `0x100000001b3`. The digest is stable across processes and toolchains, so
/// the same config always fingerprints the same — that stability is the
/// receipt. It is a fingerprint, not a signature: it shows a config is
/// unchanged, and proves nothing about who produced it.
pub fn schema_hash(config: &str) -> String {
    const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = FNV_OFFSET_BASIS;
    for byte in config.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    format!("{hash:016x}")
}

/// Read a required string field from `args`, naming it on failure.
fn field_str(args: &Value, name: &str) -> anyhow::Result<String> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("'{name}' must be a string"))
}

/// CLI-shaped entry point: serialise one embed spec and return its receipt.
///
/// Input is an object with `transport` and `version` strings and an optional
/// `pinned` boolean (absent means unpinned, so a `stdio` spec without it is
/// refused by [`emit`]). The receipt carries the serialised `config`, its
/// [`schema_hash`] fingerprint, and the spec fields it was built from, with
/// `cache` always `"off"`.
///
/// Errors name the refused transport or the malformed field, so a bad call
/// can never be mistaken for a generated config.
pub fn run(args: &Value) -> anyhow::Result<Value> {
    if !args.is_object() && !args.is_null() {
        return Err(anyhow!("'args' must be an object"));
    }
    let pinned = match args.get("pinned") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err(anyhow!("'pinned' must be a boolean")),
    };
    let spec = EmbedSpec::new(
        field_str(args, "transport")?,
        field_str(args, "version")?,
        pinned,
    );
    let config = emit(&spec).map_err(anyhow::Error::msg)?;
    let hash = schema_hash(&config);
    Ok(json!({
        "kind": "embed_generator",
        "schema": SCHEMA,
        "transport": spec.transport,
        "version": spec.version,
        "pinned": spec.pinned,
        "cache": "off",
        "config": config,
        "schema_hash": hash,
    }))
}
