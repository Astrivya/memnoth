//! F29 — tool provenance chain, wired to `mn evidence <subject>`.
//!
//! [`crate::evidence_links`] is an unwired pure core: it records typed
//! `evidence_for` links and a review queue, but no CLI path ever reaches it.
//! This module is that path. It takes the immutable source identities the
//! core defines, seals them into a hash-chained provenance chain for one named
//! artefact, and verifies the chain **offline** — no network, no cloud, no
//! model call, no store write.
//!
//! A link body is a `SourceIdentity` plus `seq`, `artefact`, `prev_hash` and
//! `relation`. Its `link_hash` is `sha256:` over the canonical JSON of that
//! body with `link_hash` removed (keys sorted recursively, arrays in order),
//! exactly the shape doctor's `mn-call/1` verifier uses. Sealing is append
//! only: `seq` is strictly monotonic and each `prev_hash` is the predecessor's
//! `link_hash`, starting from a fixed genesis hash.
//!
//! Verification states are deliberately honest:
//!
//! * `verified` — every link seals correctly, the chain is contiguous from
//!   seq 1, and a supplied checkpoint's head matches;
//! * `truncated` — the checkpoint names a head seq beyond the links presented;
//! * `fork` — one seq carries two hashes, or the head diverges from the
//!   checkpoint;
//! * `broken` — a bad relation, seq, predecessor or recomputed hash;
//! * `empty` — no links recorded, which is not the same as verified.
//!
//! Hashes bind bodies; they do not prove authorship. Nothing here claims a
//! signature, a cloud anchor, a team merge, or that a passing test closes the
//! F29 gate.

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::cli::EvidenceArgs;
use crate::evidence_links::{EVIDENCE_FOR, SourceIdentity};

/// Document schema this module emits.
pub const SCHEMA: &str = "mn-provenance/1";
/// Verdict schema returned by [`verify_chain`].
pub const VERDICT_SCHEMA: &str = "mn-provenance-verify/1";
/// The empty predecessor. Fixed, so a chain can be verified with no history.
pub const GENESIS_HASH: &str =
    "sha256:0000000000000000000000000000000000000000000000000000000000000000";

/// Fences carried in the envelope so a reader of the JSON sees the same
/// boundary as a reader of the code.
pub const CLAIM_FENCE: [&str; 5] = [
    "offline: no network, cloud, model call or store write on this path",
    "hashes bind link bodies; they do not prove authorship or a signature",
    "a truncated or forked chain is reported by name, never verified",
    "the evidence_links core is read here; no link is rewritten or repaired",
    "no team, cross-host or cloud completeness claim — this chain is local",
];

/// One sealed link in an artefact's provenance chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainLink {
    /// 1-based, strictly monotonic position in this chain.
    pub seq: u64,
    /// The named artefact this chain belongs to.
    pub artefact: String,
    /// `link_hash` of the predecessor, or [`GENESIS_HASH`] for seq 1.
    pub prev_hash: String,
    /// Typed relation from the pure core, always [`EVIDENCE_FOR`].
    pub relation: String,
    /// The immutable source identity recorded by the pure core.
    pub source: SourceIdentity,
    /// `sha256:` over the canonical body with this field removed.
    pub link_hash: String,
}

/// An anchor that pins the expected head of a chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    /// Artefact the checkpoint was taken for.
    pub artefact: String,
    /// Highest seq the anchor commits to.
    pub head_seq: u64,
    /// `link_hash` of that head.
    pub head_hash: String,
}

/// A provenance chain for one artefact, with an optional anchor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenanceChain {
    /// The named artefact.
    pub artefact: String,
    /// Sealed links, in `seq` order.
    pub links: Vec<ChainLink>,
    /// Optional head anchor used to detect truncation and fork.
    pub checkpoint: Option<Checkpoint>,
}

/// Recursively sort object keys so stored key order never moves a hash.
fn canonicalize(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = serde_json::Map::new();
            for key in keys {
                out.insert(key.clone(), canonicalize(&map[key]));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize).collect()),
        other => other.clone(),
    }
}

/// `sha256:<hex>` over the canonical JSON text of `value`.
pub fn hash_value(value: &Value) -> String {
    let canonical = canonicalize(value);
    let text = serde_json::to_string(&canonical).unwrap_or_default();
    let digest = Sha256::digest(text.as_bytes());
    let mut out = String::with_capacity(7 + digest.len() * 2);
    out.push_str("sha256:");
    for byte in digest.iter() {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// The canonical, unsealed body of a link. `link_hash` is excluded so the
/// verifier can recompute it from exactly the fields a writer sealed.
pub fn link_body(link: &ChainLink) -> Value {
    canonicalize(&json!({
        "seq": link.seq,
        "artefact": link.artefact,
        "prev_hash": link.prev_hash,
        "relation": link.relation,
        "source": {
            "symbol": link.source.symbol,
            "file": link.source.file,
            "revision": link.source.revision,
        },
    }))
}

/// Seal one link onto `prev_hash`. Pure: no clock, no IO, no randomness.
pub fn seal_link(seq: u64, artefact: &str, prev_hash: &str, source: &SourceIdentity) -> ChainLink {
    let link = ChainLink {
        seq,
        artefact: artefact.to_string(),
        prev_hash: prev_hash.to_string(),
        relation: EVIDENCE_FOR.to_string(),
        source: source.clone(),
        link_hash: String::new(),
    };
    let link_hash = hash_value(&link_body(&link));
    ChainLink { link_hash, ..link }
}

/// Build a chain for `artefact` from immutable source identities. When
/// `anchored` is true the chain's own head becomes its checkpoint, which is
/// what makes a later truncation detectable offline.
pub fn build_chain(artefact: &str, sources: &[SourceIdentity], anchored: bool) -> ProvenanceChain {
    let mut links = Vec::with_capacity(sources.len());
    let mut prev = GENESIS_HASH.to_string();
    for (index, source) in sources.iter().enumerate() {
        let link = seal_link(index as u64 + 1, artefact, &prev, source);
        prev.clone_from(&link.link_hash);
        links.push(link);
    }
    let checkpoint = anchored.then(|| Checkpoint {
        artefact: artefact.to_string(),
        head_seq: links.len() as u64,
        head_hash: prev,
    });
    ProvenanceChain {
        artefact: artefact.to_string(),
        links,
        checkpoint,
    }
}

fn verdict(
    state: &str,
    count: usize,
    head_seq: Option<u64>,
    head_hash: Option<&str>,
    detail: String,
) -> Value {
    json!({
        "schema": VERDICT_SCHEMA,
        "state": state,
        "ok": state == "verified",
        "count": count,
        "head_seq": head_seq,
        "head_hash": head_hash,
        "detail": detail,
        "offline": true,
    })
}

/// Verify a chain offline. Every hash is recomputed locally; the only inputs
/// are the links and the optional checkpoint already held in `chain`.
pub fn verify_chain(chain: &ProvenanceChain) -> Value {
    if chain.links.is_empty() {
        return verdict(
            "empty",
            0,
            None,
            None,
            "no provenance links were recorded for this artefact".to_string(),
        );
    }

    let mut expected_seq = 1u64;
    let mut expected_prev = GENESIS_HASH.to_string();
    let mut seen: BTreeMap<u64, String> = BTreeMap::new();
    for link in &chain.links {
        if let Some(first) = seen.get(&link.seq)
            && first != &link.link_hash
        {
            return verdict(
                "fork",
                chain.links.len(),
                Some(link.seq),
                Some(&link.link_hash),
                format!(
                    "fork: seq {} appears with two different link hashes {first} and {}",
                    link.seq, link.link_hash
                ),
            );
        }
        seen.insert(link.seq, link.link_hash.clone());

        if link.seq != expected_seq {
            return verdict(
                "broken",
                chain.links.len(),
                Some(link.seq),
                Some(&link.link_hash),
                format!(
                    "chain break at seq {}: expected seq {}",
                    link.seq, expected_seq
                ),
            );
        }
        if link.relation != EVIDENCE_FOR {
            return verdict(
                "broken",
                chain.links.len(),
                Some(link.seq),
                Some(&link.link_hash),
                format!(
                    "seq {} is an unsupported relation {:?}",
                    link.seq, link.relation
                ),
            );
        }
        if link.prev_hash != expected_prev {
            return verdict(
                "broken",
                chain.links.len(),
                Some(link.seq),
                Some(&link.link_hash),
                format!(
                    "seq {} prev_hash {} does not match predecessor hash {}",
                    link.seq, link.prev_hash, expected_prev
                ),
            );
        }
        let recomputed = hash_value(&link_body(link));
        if recomputed != link.link_hash {
            return verdict(
                "broken",
                chain.links.len(),
                Some(link.seq),
                Some(&link.link_hash),
                format!(
                    "link_hash mismatch at seq {}: recomputed {recomputed}, found {}",
                    link.seq, link.link_hash
                ),
            );
        }
        expected_prev.clone_from(&link.link_hash);
        expected_seq += 1;
    }

    let head = chain.links.last().expect("links is not empty");
    if let Some(checkpoint) = &chain.checkpoint {
        if checkpoint.artefact != chain.artefact {
            return verdict(
                "broken",
                chain.links.len(),
                Some(head.seq),
                Some(&head.link_hash),
                "checkpoint names a different artefact".to_string(),
            );
        }
        if checkpoint.head_seq > head.seq {
            return verdict(
                "truncated",
                chain.links.len(),
                Some(head.seq),
                Some(&head.link_hash),
                format!(
                    "truncated: checkpoint head seq {} but only {} link(s) presented",
                    checkpoint.head_seq, head.seq
                ),
            );
        }
        if checkpoint.head_seq < head.seq {
            return verdict(
                "broken",
                chain.links.len(),
                Some(head.seq),
                Some(&head.link_hash),
                format!(
                    "{} link(s) exceed checkpoint head seq {}",
                    head.seq, checkpoint.head_seq
                ),
            );
        }
        if checkpoint.head_hash != head.link_hash {
            return verdict(
                "fork",
                chain.links.len(),
                Some(head.seq),
                Some(&head.link_hash),
                format!(
                    "fork: head hash {} diverges from checkpoint {}",
                    head.link_hash, checkpoint.head_hash
                ),
            );
        }
    }

    verdict(
        "verified",
        chain.links.len(),
        Some(head.seq),
        Some(&head.link_hash),
        format!(
            "{} link(s) verified offline against the local hash chain",
            chain.links.len()
        ),
    )
}

/// JSON form of a chain, for the envelope. Kept separate from the typed core
/// so the verifier never depends on a rendering decision.
pub fn chain_to_value(chain: &ProvenanceChain) -> Value {
    let links = chain
        .links
        .iter()
        .map(|link| {
            json!({
                "seq": link.seq,
                "artefact": link.artefact,
                "prev_hash": link.prev_hash,
                "relation": link.relation,
                "source": {
                    "symbol": link.source.symbol,
                    "file": link.source.file,
                    "revision": link.source.revision,
                },
                "link_hash": link.link_hash,
            })
        })
        .collect::<Vec<_>>();
    let checkpoint = match &chain.checkpoint {
        Some(cp) => json!({
            "artefact": cp.artefact,
            "head_seq": cp.head_seq,
            "head_hash": cp.head_hash,
        }),
        None => Value::Null,
    };
    json!({
        "artefact": chain.artefact,
        "links": links,
        "checkpoint": checkpoint,
    })
}

/// The self-derived source identity used when only an artefact name is given:
/// the name is the symbol and file, and its revision is a content hash, never
/// an invented commit or author.
pub fn identity_source(artefact: &str) -> SourceIdentity {
    SourceIdentity {
        symbol: artefact.to_string(),
        file: artefact.to_string(),
        revision: hash_value(&json!({
            "artefact": artefact,
            "relation": EVIDENCE_FOR,
        })),
    }
}

/// Build, seal and verify a chain from supplied source identities. This is
/// the real path a caller with a vault can use: read identities through the
/// pure core, pass them here, and get one honest envelope back.
pub fn run_with_sources(
    args: &EvidenceArgs,
    sources: &[SourceIdentity],
    anchored: bool,
) -> Result<Value> {
    let artefact = args.subject.trim();
    if artefact.is_empty() {
        bail!("an artefact name is required to build a provenance chain");
    }
    let chain = build_chain(artefact, sources, anchored);
    let verification = verify_chain(&chain);
    let references = chain
        .links
        .iter()
        .map(|link| link.link_hash.clone())
        .collect::<Vec<_>>();
    Ok(json!({
        "schema": SCHEMA,
        "artefact": artefact,
        "relation": EVIDENCE_FOR,
        "chain": chain_to_value(&chain),
        "verification": verification,
        "links_text": crate::evidence_links::render_evidence_links(&references),
        "claim_fence": CLAIM_FENCE,
    }))
}

/// Entry point for `mn evidence <subject>`. With only a name available it
/// builds a one-link local chain, verifies it offline and returns the typed
/// envelope. Callers holding real source identities should use
/// [`run_with_sources`] so the chain reflects what the vault actually recorded.
pub fn run(args: &EvidenceArgs) -> Result<Value> {
    let artefact = args.subject.trim();
    if artefact.is_empty() {
        bail!("an artefact name is required to build a provenance chain");
    }
    run_with_sources(args, &[identity_source(artefact)], true)
}
