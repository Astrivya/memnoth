//! Wave-6 F146 — Org hierarchy inheritance: one boolean setting, resolved across
//! org → team → project (F146).
//!
//! This is a pure core. It reads no files, holds no state and consults no
//! network or clock: every declaration arrives in `scopes` and the answer is a
//! value derived from those strings alone. It is not wired into `lib.rs` by
//! this slice; the integration is one `pub mod org_hierarchy;` there.
//!
//! # Declaration format
//!
//! Each entry in `scopes` is one declaration, widest first by convention:
//!
//! ```text
//! <scope>:<key>=<allow|deny>
//! ```
//!
//! for example `"org:share=allow"`, `"team:share=deny"` and
//! `"project:share=allow"`. The scope token is the level name (`org`, `team`
//! or `project`), case-insensitive; tenant ids are irrelevant to precedence
//! and are therefore not part of the token. An entry with no key
//! (`"org=deny"`) is a wildcard that applies to every key. `allow`/`true`/`1`
//! and `deny`/`false`/`0` are the accepted decisions, also case-insensitive.
//!
//! # Resolution
//!
//! [`effective`] keeps only declarations for `key`, then picks the winner by:
//!
//! 1. **Narrower wins.** `project` outranks `team`, which outranks `org`, so a
//!    narrower allow narrows a wider deny rather than being blocked by it.
//! 2. **Deny wins on a tie.** Two declarations at the same level disagree →
//!    deny. This is only a same-level tie-break; it never promotes a wider
//!    deny above a narrower allow.
//! 3. **Input order breaks a full tie.** Equal level and equal decision keep
//!    the earlier declaration, so the answer is stable and reproducible.
//!
//! A malformed entry (no `=`, unknown scope, unknown decision) or a
//! declaration for another key is ignored, not guessed at. [`explain`] lists
//! those under `ignored` with a reason, so a receipt cannot claim that every
//! input was consulted.
//!
//! [`effective`] returns `None` only when no declaration applies to `key`.
//! `None` means "not stated", never "allowed"; a caller enforcing a gate must
//! resolve it to deny itself.

use serde_json::{Value, json};

/// The three levels, widest first, with their precedence rank.
const LEVELS: [(&str, u8); 3] = [("org", 0), ("team", 1), ("project", 2)];

/// One parsed declaration. The borrowed strings keep the caller's spelling;
/// only the canonical scope label and the rank are normalised here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Declaration<'a> {
    scope: &'static str,
    rank: u8,
    key: Option<&'a str>,
    effect: bool,
    index: usize,
}

/// The stable label of a scope token, with its rank.
fn level_of(token: &str) -> Option<(u8, &'static str)> {
    let token = token.trim().to_ascii_lowercase();
    LEVELS
        .iter()
        .find(|(name, _)| *name == token)
        .map(|(name, rank)| (*rank, *name))
}

/// An ignored-input row for the receipt. `reason` is a stable token, and the
/// original entry is echoed verbatim so the omission is auditable.
fn ignored(entry: &str, reason: &'static str, index: usize) -> Value {
    json!({ "index": index, "entry": entry, "reason": reason })
}

/// Parse one declaration for `key`. Other keys and malformed entries are
/// returned as a receipt row rather than silently dropped.
fn parse<'a>(entry: &'a str, key: &str, index: usize) -> Result<Declaration<'a>, Value> {
    let trimmed = entry.trim();
    let Some((left, right)) = trimmed.split_once('=') else {
        return Err(ignored(trimmed, "missing-decision", index));
    };

    let (scope_token, named_key) = match left.find(':') {
        Some(colon) => (&left[..colon], Some(left[colon + 1..].trim())),
        None => (left, None),
    };
    let Some((rank, scope)) = level_of(scope_token) else {
        return Err(ignored(trimmed, "unrecognised-scope", index));
    };
    if named_key.is_some_and(|named| named != key) {
        return Err(ignored(trimmed, "other-key", index));
    }

    let effect = match right.trim().to_ascii_lowercase().as_str() {
        "allow" | "true" | "1" => true,
        "deny" | "false" | "0" => false,
        _ => return Err(ignored(trimmed, "unrecognised-decision", index)),
    };

    Ok(Declaration {
        scope,
        rank,
        key: named_key,
        effect,
        index,
    })
}

/// Parse every entry once, separating applicable declarations from the
/// receipt rows for inputs that did not apply.
fn collect<'a>(scopes: &[&'a str], key: &str) -> (Vec<Declaration<'a>>, Vec<Value>) {
    let mut declarations = Vec::new();
    let mut ignored_rows = Vec::new();
    for (index, entry) in scopes.iter().enumerate() {
        match parse(entry, key, index) {
            Ok(declaration) => declarations.push(declaration),
            Err(row) => ignored_rows.push(row),
        }
    }
    (declarations, ignored_rows)
}

/// The winning declaration, or `None` when the key was never declared.
///
/// Precedence is rank first, then deny over allow, then the earlier entry.
/// The comparator is strict for distinct indices, so `max_by` has no
/// "last equal element" ambiguity to resolve.
fn winning<'a, 'b>(declarations: &'a [Declaration<'b>]) -> Option<&'a Declaration<'b>> {
    declarations.iter().max_by(|a, b| {
        a.rank
            .cmp(&b.rank)
            .then_with(|| b.effect.cmp(&a.effect))
            .then_with(|| b.index.cmp(&a.index))
    })
}

/// The effective boolean for `key`, after narrower-wins inheritance.
///
/// `None` means no declaration applied; it is not an allow. See the module
/// docs for the declaration format and the full precedence order.
pub fn effective(scopes: &[&str], key: &str) -> Option<bool> {
    let (declarations, _) = collect(scopes, key);
    winning(&declarations).map(|declaration| declaration.effect)
}

/// The same answer as [`effective`], with a receipt naming the winning scope.
///
/// The returned object always carries `key`, `scope`, `decision`, `effective`,
/// `reason`, `considered` and `ignored`. `scope`, `decision` and `effective`
/// are `null` when nothing applied, so "not stated" is never rendered as a
/// verdict. `considered` lists every applicable declaration in input order;
/// `ignored` lists every input that did not apply, with a stable reason.
///
/// `reason` is one of `no-declaration`, `narrower-deny`, `narrower-allow` or
/// `same-scope-deny-wins`. The last names the only case where deny beats an
/// allow: both at the same level, where neither is narrower than the other.
pub fn explain(scopes: &[&str], key: &str) -> Value {
    let (declarations, ignored_rows) = collect(scopes, key);
    let considered: Vec<Value> = declarations
        .iter()
        .map(|declaration| {
            json!({
                "index": declaration.index,
                "scope": declaration.scope,
                "key": declaration.key,
                "decision": if declaration.effect { "allow" } else { "deny" },
                "rank": declaration.rank,
            })
        })
        .collect();

    let Some(chosen) = winning(&declarations) else {
        return json!({
            "key": key,
            "scope": Value::Null,
            "decision": Value::Null,
            "effective": Value::Null,
            "reason": "no-declaration",
            "considered": considered,
            "ignored": ignored_rows,
        });
    };

    let same_level_rival = declarations.iter().any(|declaration| {
        declaration.index != chosen.index
            && declaration.rank == chosen.rank
            && declaration.effect != chosen.effect
    });
    let reason = if !chosen.effect && same_level_rival {
        "same-scope-deny-wins"
    } else if chosen.effect {
        "narrower-allow"
    } else {
        "narrower-deny"
    };

    json!({
        "key": key,
        "scope": chosen.scope,
        "decision": if chosen.effect { "allow" } else { "deny" },
        "effective": chosen.effect,
        "reason": reason,
        "considered": considered,
        "ignored": ignored_rows,
    })
}
