//! Wave-6 F29 — alternate provenance-chain surface: a walkable id→hash receipt chain.
//!
//! This is the compact sibling of the wired F29 evidence surface. It answers
//! three questions over values already in hand, with no I/O, no clock, no
//! network and no store write:
//!
//! * [`chain`] walks the steps from the genesis step to the terminal step and
//!   returns their hashes in order;
//! * [`verify_at`] recomputes one step's hash from a caller-held secret and
//!   answers whether that step's body was changed;
//! * dropping a step breaks the walk, and rewriting the cut link to look
//!   terminal invalidates the seal on the step that was kept.
//!
//! A [`Step`] is one link: `id` names it, `from` is the predecessor's `hash`
//! (empty at genesis), `to` is the successor's `id` (empty at the terminal), and
//! `hash` binds `secret`, `id`, `from` and `to`. The walk therefore goes from an
//! id to its hash, then to the successor whose `from` is that hash, all the way
//! to the end. Every step must lie on the single genesis-to-terminal path, so
//! orphans, forks and cycles are refused rather than silently skipped.
//!
//! # Honesty fence
//!
//! `hash` is a keyed integrity checksum, not a signature and not proof of
//! authorship. A passing check means the bytes still agree with the secret; it
//! does not mean a person approved them, that a cloud anchor exists, or that a
//! step never created is now missing.

use std::collections::{BTreeMap, BTreeSet};

/// Result type local to this module so the file also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

const HASH_PREFIX: &str = "h1:";
const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

/// One sealed link in a receipt chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// Name of this step. Unique within a chain.
    pub id: String,
    /// Predecessor's `hash`; empty only at the genesis step.
    pub from: String,
    /// Successor's `id`; empty only at the terminal step.
    pub to: String,
    /// Keyed checksum of `secret`, `id`, `from` and `to`.
    pub hash: String,
}

fn fnv1a(bytes: &[u8], seed: u64) -> u64 {
    let mut hash = seed;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// Length-delimited, domain-separated keyed digest. Two independent FNV-1a
/// streams give a 32-hex-digit checksum; no external crate is needed.
fn keyed_digest(secret: &str, id: &str, from: &str, to: &str) -> String {
    let mut bytes = Vec::new();
    for field in [secret, id, from, to] {
        bytes.extend_from_slice(&(field.len() as u64).to_le_bytes());
        bytes.extend_from_slice(field.as_bytes());
    }
    let first = fnv1a(&bytes, FNV_OFFSET);
    let second = fnv1a(&bytes, FNV_OFFSET ^ 0x9e3779b97f4a7c15);
    format!("{HASH_PREFIX}{first:016x}{second:016x}")
}

/// Build a sealed step from its fields and a caller-held secret. Pure: no
/// clock, randomness, I/O or store is read.
pub fn seal(id: &str, from: &str, to: &str, secret: &str) -> Step {
    Step {
        id: id.to_string(),
        from: from.to_string(),
        to: to.to_string(),
        hash: keyed_digest(secret, id, from, to),
    }
}

/// Walk the chain from genesis to terminal and return its hashes end-to-end.
///
/// The walk starts at the one step with an empty `from`, emits that step's
/// `hash`, follows `to` to the next step's `id`, and requires that next step's
/// `from` to equal the hash just emitted. It ends at the one step with an empty
/// `to`. Empty input, more than one root or terminal, duplicate ids, a missing
/// successor, a mismatched predecessor, a cycle or any step left off the path
/// are all named errors rather than an empty or partial answer.
pub fn chain(steps: &[Step]) -> Result<Vec<String>> {
    let mut by_id = BTreeMap::new();
    for step in steps {
        if by_id.insert(step.id.as_str(), step).is_some() {
            return Err(format!("duplicate step id {:?}", step.id));
        }
    }

    let roots: Vec<&Step> = steps.iter().filter(|step| step.from.is_empty()).collect();
    if roots.len() != 1 {
        return Err(format!(
            "expected one genesis step with empty from, found {}",
            roots.len()
        ));
    }
    let terminals = steps.iter().filter(|step| step.to.is_empty()).count();
    if terminals != 1 {
        return Err(format!(
            "expected one terminal step with empty to, found {terminals}"
        ));
    }

    let mut hashes = Vec::with_capacity(steps.len());
    let mut visited = BTreeSet::new();
    let mut current: &Step = roots[0];
    let mut previous_hash = "";

    loop {
        if !visited.insert(current.id.as_str()) {
            return Err(format!("cycle at step {:?}", current.id));
        }
        if current.from != previous_hash {
            return Err(format!(
                "step {:?} names predecessor hash {:?}, expected {:?}",
                current.id, current.from, previous_hash
            ));
        }
        hashes.push(current.hash.clone());
        previous_hash = current.hash.as_str();

        if current.to.is_empty() {
            break;
        }
        let successor = current.to.as_str();
        let next = by_id.get(successor).copied().ok_or_else(|| {
            format!(
                "step {:?} points to missing successor {successor:?}",
                current.id
            )
        })?;
        current = next;
    }

    if hashes.len() != steps.len() {
        return Err(format!(
            "{} step(s) are not on the genesis-to-terminal walk",
            steps.len() - hashes.len()
        ));
    }
    Ok(hashes)
}

/// Verify one step offline. The only inputs are the steps, the requested id and
/// the secret; the step's hash is recomputed from its sealed body and compared.
/// An unknown id, a changed field or a wrong secret all answer `false`.
pub fn verify_at(s: &[Step], id: &str, secret: &str) -> bool {
    s.iter()
        .find(|step| step.id == id)
        .is_some_and(|step| keyed_digest(secret, &step.id, &step.from, &step.to) == step.hash)
}
