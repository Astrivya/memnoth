//! Wave-6 F142 — shared skills/playbooks library: a pinned export snapshot with
//! provenance, and an import that refuses a tampered manifest.
//!
//! A library of skills is only shareable if the receiving side can tell
//! whether what arrived is what was sent. [`export`] therefore does not emit
//! a bare list: it emits a **pinned manifest** — a snapshot in which every
//! skill carries a SHA-256 over its own `(id, body, pinned)` triple and the
//! manifest as a whole carries a `manifest_hash` over those per-skill hashes
//! in order. [`import`] recomputes every hash before handing back a single
//! skill; a changed body, a flipped `pinned` flag, a dropped or reordered
//! skill, or an edited count is refused rather than quietly imported.
//!
//! Provenance here is deliberately narrow and stated plainly. The manifest
//! records the schema, the hash algorithm, the skill count, how many skills
//! were pinned, and the hash each skill had at export time. There is no
//! timestamp and no clock: identical libraries produce identical manifests,
//! so an export can be diffed and re-exported bit-for-bit. The hashes are
//! tamper-evidence, not a signature — there is no key — so they prove a
//! manifest matches what [`export`] produced, not who produced it.
//!
//! `pinned` on a skill means that skill's body is locked at its exported
//! form. An unpinned skill is still exported and still hash-checked, but it
//! is never presented as pinned: its id appears in `unpinned`/`flagged` on
//! the manifest and on the [`run`] receipt, with a per-skill `flagged: true`.
//!
//! This module is self-contained (`anyhow`, `serde_json`, `sha2` — all
//! existing dependencies) so a test can include it by `#[path]` before it is
//! wired into `lib.rs`.

use std::collections::HashSet;

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Schema tag written into every manifest and receipt this module emits.
pub const SCHEMA: &str = "mn-skills-library/1";

/// Hash algorithm recorded in the manifest's provenance fields.
pub const HASH_ALGORITHM: &str = "sha256";

/// One skill (or playbook) in the shared library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    /// Stable identity of the skill. `id` is the library key: ids are unique.
    pub id: String,
    /// The skill body, carried byte-for-byte through export and import.
    pub body: String,
    /// Whether this skill's body is pinned at its exported form.
    pub pinned: bool,
}

/// Lowercase hex encoding, written out so this module needs no `hex` crate
/// feature beyond the digest itself.
fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Append one length-prefixed field to `material`.
///
/// Length-prefixing keeps field boundaries unambiguous: `("ab", "c")` and
/// `("a", "bc")` hash differently, so a moved character cannot smuggle a
/// different skill past the hash.
fn push_field(material: &mut Vec<u8>, bytes: &[u8]) {
    material.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    material.extend_from_slice(bytes);
}

/// SHA-256 (hex) over the schema, `id`, `body` and `pinned` of one skill.
///
/// Hashing all four fields under the schema tag means tampering with a body,
/// renaming a skill, or flipping its pinned flag all change the digest.
fn skill_hash(skill: &Skill) -> String {
    let mut material = Vec::new();
    push_field(&mut material, SCHEMA.as_bytes());
    push_field(&mut material, skill.id.as_bytes());
    push_field(&mut material, skill.body.as_bytes());
    push_field(&mut material, &[u8::from(skill.pinned)]);
    hex(&Sha256::digest(&material))
}

/// SHA-256 (hex) over the count and the ordered per-skill hashes.
///
/// Hashing the ordered hashes (rather than the bodies again) binds the exact
/// set, order and contents in one value: dropping, adding or reordering a
/// skill changes the manifest hash even before its own hash is checked.
fn manifest_hash(hashes: &[String]) -> String {
    let mut material = Vec::new();
    push_field(&mut material, SCHEMA.as_bytes());
    push_field(&mut material, HASH_ALGORITHM.as_bytes());
    material.extend_from_slice(&(hashes.len() as u64).to_be_bytes());
    for hash in hashes {
        push_field(&mut material, hash.as_bytes());
    }
    hex(&Sha256::digest(&material))
}

/// Build the pinned snapshot document for `skills` under `event`.
///
/// The document is both the export manifest and the [`run`] receipt shape:
/// `schema`, `event`, `pinned: true` (the snapshot itself is pinned — every
/// row is hash-locked), `hash_algorithm`, `skill_count`, `pinned_count`,
/// `unpinned_count`, `unpinned` and `flagged` (the same ids, named both ways
/// a reader reaches for them), `manifest_hash`, and one row per skill with
/// `id`, `body`, `pinned`, `hash` (also spelled `sha256`) and `flagged`.
/// Input order is preserved, so the snapshot round-trips losslessly.
fn snapshot(skills: &[Skill], event: &str) -> Value {
    let mut rows = Vec::with_capacity(skills.len());
    let mut hashes = Vec::with_capacity(skills.len());
    let mut unpinned: Vec<String> = Vec::new();
    let mut pinned_count = 0usize;
    for skill in skills {
        let hash = skill_hash(skill);
        hashes.push(hash.clone());
        if skill.pinned {
            pinned_count += 1;
        } else {
            unpinned.push(skill.id.clone());
        }
        rows.push(json!({
            "id": skill.id,
            "body": skill.body,
            "pinned": skill.pinned,
            "hash": hash,
            "sha256": hash,
            "flagged": !skill.pinned,
        }));
    }
    let unpinned_count = unpinned.len();
    json!({
        "schema": SCHEMA,
        "event": event,
        "pinned": true,
        "hash_algorithm": HASH_ALGORITHM,
        "skill_count": skills.len(),
        "pinned_count": pinned_count,
        "unpinned_count": unpinned_count,
        "unpinned": unpinned,
        "flagged": unpinned,
        "manifest_hash": manifest_hash(&hashes),
        "skills": rows,
    })
}

/// Export `skills` as a pinned manifest (see the module docs).
///
/// The manifest preserves input order and every field, including unpinned
/// skills — those are flagged, not dropped. Re-exporting an imported
/// library reproduces the manifest exactly. Note that [`import`] refuses a
/// manifest whose ids repeat, since `id` is the library key.
pub fn export(skills: &[Skill]) -> Value {
    snapshot(skills, "export")
}

/// Verify a `key` count field, when present, against the observed rows.
///
/// A present-but-wrong count means the manifest no longer describes its own
/// contents, so it is refused as tampered rather than trusted.
fn check_count(manifest: &Value, key: &str, expected: usize) -> Result<(), String> {
    if let Some(raw) = manifest.get(key) {
        let observed = raw
            .as_u64()
            .ok_or_else(|| format!("manifest.{key} must be a non-negative integer"))?;
        if observed != expected as u64 {
            return Err(format!(
                "manifest.{key} is {observed} but the manifest holds {expected} \
                 skill(s): manifest is tampered or corrupt"
            ));
        }
    }
    Ok(())
}

/// Import a pinned manifest, verifying every hash before returning skills.
///
/// Refusal is the point: an unsupported `schema`/`hash_algorithm`, a missing
/// or wrongly typed field, a duplicate or empty `id`, a per-skill `hash`
/// that does not match the recomputed digest of `(id, body, pinned)`, a
/// `manifest_hash` mismatch, or a count that disagrees with the rows all
/// return `Err` and import nothing. An unpinned skill is *not* a refusal —
/// it imports with `pinned: false` and is flagged by [`run`]'s receipt.
///
/// `skill_count`, `pinned_count`, `unpinned_count` and `manifest_hash` are
/// verified when present; a minimal manifest carrying only `skills` with
/// per-skill hashes still imports, because the per-skill hashes are the
/// lock. Any skill that survives verification is byte-identical to the one
/// that was exported.
pub fn import(manifest: &Value) -> std::result::Result<Vec<Skill>, String> {
    if !manifest.is_object() {
        return Err("manifest must be a JSON object".to_string());
    }
    if let Some(schema) = manifest.get("schema") {
        match schema.as_str() {
            Some(value) if value == SCHEMA => {}
            _ => {
                return Err(format!(
                    "unsupported manifest schema {:?}: expected {SCHEMA:?}",
                    schema.to_string()
                ));
            }
        }
    }
    if let Some(algorithm) = manifest.get("hash_algorithm") {
        match algorithm.as_str() {
            Some(value) if value == HASH_ALGORITHM => {}
            _ => {
                return Err(format!(
                    "unsupported manifest hash_algorithm {:?}: expected {HASH_ALGORITHM:?}",
                    algorithm.to_string()
                ));
            }
        }
    }

    let rows = manifest
        .get("skills")
        .and_then(Value::as_array)
        .ok_or_else(|| "manifest.skills must be an array".to_string())?;

    let mut skills: Vec<Skill> = Vec::with_capacity(rows.len());
    let mut hashes: Vec<String> = Vec::with_capacity(rows.len());
    let mut seen: HashSet<String> = HashSet::new();
    let mut pinned_count = 0usize;
    for (i, row) in rows.iter().enumerate() {
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| format!("manifest.skills[{i}].id must be a non-empty string"))?
            .to_string();
        if !seen.insert(id.clone()) {
            return Err(format!("duplicate skill id '{id}' in manifest"));
        }
        let body = row
            .get("body")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("manifest.skills[{i}].body must be a string"))?
            .to_string();
        let pinned = row
            .get("pinned")
            .and_then(Value::as_bool)
            .ok_or_else(|| format!("manifest.skills[{i}].pinned must be a boolean"))?;
        if pinned {
            pinned_count += 1;
        }
        let stored = row
            .get("hash")
            .or_else(|| row.get("sha256"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                format!("manifest.skills[{i}].hash must be the exported unsigned hex digest")
            })?;
        let skill = Skill { id, body, pinned };
        let expected = skill_hash(&skill);
        if stored != expected {
            return Err(format!(
                "hash mismatch for skill '{}' at skills[{i}]: \
                 manifest is tampered or corrupt",
                skill.id
            ));
        }
        hashes.push(expected);
        skills.push(skill);
    }

    check_count(manifest, "skill_count", skills.len())?;
    check_count(manifest, "pinned_count", pinned_count)?;
    check_count(manifest, "unpinned_count", skills.len() - pinned_count)?;

    if let Some(raw) = manifest.get("manifest_hash") {
        let stored = raw
            .as_str()
            .ok_or_else(|| "manifest.manifest_hash must be a string".to_string())?;
        if stored != manifest_hash(&hashes) {
            return Err("manifest_hash mismatch: manifest is tampered or corrupt".to_string());
        }
    }

    Ok(skills)
}

/// CLI-shaped entry point.
///
/// * `{"skills": [{"id", "body", "pinned"?}, …]}` exports: returns the
///   pinned manifest from [`export`]. `pinned` may be omitted and defaults
///   to `false` — the skill then appears in `flagged`/`unpinned`.
/// * `{"manifest": {…}}` imports: verifies via [`import`] (a tampered
///   manifest is an error, never a partial import) and returns the same
///   snapshot shape with `event: "import"`, so unpinned skills are flagged
///   on the receipt by id and per row.
///
/// Neither field present is an error rather than a silent empty library.
pub fn run(args: &Value) -> Result<Value> {
    if let Some(manifest) = args.get("manifest") {
        let skills = import(manifest).map_err(|error| anyhow!("{error}"))?;
        return Ok(snapshot(&skills, "import"));
    }

    let raw = args
        .get("skills")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'skills' array or 'manifest' object"))?;
    let mut skills: Vec<Skill> = Vec::with_capacity(raw.len());
    for (i, row) in raw.iter().enumerate() {
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| anyhow!("skills[{i}].id must be a non-empty string"))?
            .to_string();
        let body = row
            .get("body")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("skills[{i}].body must be a string"))?
            .to_string();
        let pinned = match row.get("pinned") {
            None => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => return Err(anyhow!("skills[{i}].pinned must be a boolean")),
        };
        skills.push(Skill { id, body, pinned });
    }
    Ok(export(&skills))
}
