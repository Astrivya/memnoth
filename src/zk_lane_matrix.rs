//! Wave-6 F61 — zero-knowledge team memory: per-lane claim matrix, gate checker core.
//!
//! This module is the checker core only. It does not implement
//! zero-knowledge cryptography: it encrypts nothing, proves nothing to a
//! verifier, and never inspects lane bytes. The caller audits each lane
//! elsewhere and hands this module one [`Lane`] per lane — a name, whether
//! the lane is plaintext, and whether privacy was claimed for it. [`check`]
//! then evaluates the claim matrix: any lane that is both claimed private
//! and plaintext kills the claim, and the receipt names every such lane.
//!
//! Two rules shape the receipt:
//!
//! * **Fail closed.** The claim holds only when no claimed-private lane is
//!   plaintext. A violation is returned as an honest receipt with
//!   `claim_holds: false`, never hidden behind a bare boolean.
//! * **Unclaimed lanes do not vote.** A plaintext lane nobody claimed was
//!   private does not affect the verdict; it is still listed in `lanes` so
//!   the receipt shows what was checked.
//!
//! Deliberately pure and dependency-free: no files, no network, no `crate::`
//! paths, so the module compiles standalone with plain `rustc`. A mislabelled
//! input lane is trusted as given — the checker judges the matrix it is
//! handed, not the lanes themselves.

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-zk-lane-matrix/1";

/// Minimal JSON-shaped value, kept dependency-free so the module compiles on
/// its own with plain `rustc`. Object keys keep their declaration order so a
/// receipt renders identically on every run.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Arr(Vec<Value>),
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// Build an object from key/value pairs, preserving their order.
    pub fn obj<K: Into<String>>(pairs: impl IntoIterator<Item = (K, Value)>) -> Self {
        Self::Obj(
            pairs
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
        )
    }

    /// Look up a field by key. Non-objects have no fields.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Borrow the string of a [`Value::Str`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Borrow the number of a [`Value::Num`].
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// Borrow the boolean of a [`Value::Bool`].
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Borrow the items of a [`Value::Arr`].
    pub fn as_arr(&self) -> Option<&[Value]> {
        match self {
            Self::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// Render a compact, deterministic JSON string for logs and receipts.
    pub fn to_json(&self) -> String {
        match self {
            Self::Null => "null".to_string(),
            Self::Bool(b) => b.to_string(),
            Self::Num(n) => n.to_string(),
            Self::Str(s) => quote(s),
            Self::Arr(items) => {
                let body: Vec<String> = items.iter().map(Self::to_json).collect();
                format!("[{}]", body.join(","))
            }
            Self::Obj(pairs) => {
                let body: Vec<String> = pairs
                    .iter()
                    .map(|(key, value)| format!("{}:{}", quote(key), value.to_json()))
                    .collect();
                format!("{{{}}}", body.join(","))
            }
        }
    }
}

/// Quote and escape a string for [`Value::to_json`].
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Errors are plain strings: the module has no dependency on any error crate.
pub type Result<T> = std::result::Result<T, String>;

/// One memory lane, as audited by the caller.
///
/// `plaintext` says the lane's content is readable without decryption.
/// `claimed_private` says a privacy claim was made for the lane. Only the
/// combination of both kills the claim in [`check`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lane {
    pub name: String,
    pub plaintext: bool,
    pub claimed_private: bool,
}

/// Evaluate the per-lane claim matrix and return the receipt.
///
/// `claim_holds` is true only when no lane is both claimed private and
/// plaintext. Every violating lane is named in `violating_lanes` and in the
/// human `reason`; every lane checked is listed in `lanes`, in input order.
pub fn check(lanes: &[Lane]) -> Value {
    let violating_lanes: Vec<Value> = lanes
        .iter()
        .filter(|lane| lane.claimed_private && lane.plaintext)
        .map(|lane| Value::Str(lane.name.clone()))
        .collect();
    let claim_holds = violating_lanes.is_empty();
    let claimed_private_count = lanes.iter().filter(|lane| lane.claimed_private).count();

    let reason = if claim_holds {
        format!(
            "claim holds: no claimed-private lane is plaintext among {} lane(s)",
            lanes.len()
        )
    } else {
        let names: Vec<String> = lanes
            .iter()
            .filter(|lane| lane.claimed_private && lane.plaintext)
            .map(|lane| lane.name.clone())
            .collect();
        format!(
            "claim fails: claimed-private lane(s) in plaintext: {}",
            names.join(", ")
        )
    };

    let lane_rows: Vec<Value> = lanes
        .iter()
        .map(|lane| {
            Value::obj([
                ("name", Value::Str(lane.name.clone())),
                ("plaintext", Value::Bool(lane.plaintext)),
                ("claimed_private", Value::Bool(lane.claimed_private)),
            ])
        })
        .collect();

    Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("claim_holds", Value::Bool(claim_holds)),
        ("violating_lanes", Value::Arr(violating_lanes)),
        ("lanes_checked", Value::Num(lanes.len() as u64)),
        (
            "claimed_private_count",
            Value::Num(claimed_private_count as u64),
        ),
        ("lanes", Value::Arr(lane_rows)),
        ("reason", Value::Str(reason)),
    ])
}

/// CLI-shaped entry point: read the lane matrix from a JSON object and
/// return its receipt.
///
/// Accepted shapes are `{"lanes": [{"name": …, "plaintext": …,`
/// `"claimed_private": …}, …]}` and a bare array of lane objects. Both
/// booleans are required on every lane: a missing flag is an error, never a
/// default, so an unreadable matrix cannot render as a holding claim. A
/// failing claim is still returned as `Ok(receipt)` — the receipt is the
/// signal; `Err` means the arguments could not be read at all.
pub fn run(args: &Value) -> Result<Value> {
    let rows = args.get("lanes").unwrap_or(args);
    let lanes = rows
        .as_arr()
        .ok_or_else(|| "zk_lane_matrix.run: 'lanes' must be an array of lane objects".to_string())?
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            lane_from_entry(entry)
                .map_err(|error| format!("zk_lane_matrix.run: lanes[{index}]: {error}"))
        })
        .collect::<Result<Vec<Lane>>>()?;
    Ok(check(&lanes))
}

/// Decode one lane object: `{"name": …, "plaintext": …, "claimed_private": …}`.
fn lane_from_entry(entry: &Value) -> Result<Lane> {
    let name = entry
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "lane.name must be a non-empty string".to_string())?;
    let plaintext = entry
        .get("plaintext")
        .and_then(Value::as_bool)
        .ok_or_else(|| "lane.plaintext is required and must be a boolean".to_string())?;
    let claimed_private = entry
        .get("claimed_private")
        .and_then(Value::as_bool)
        .ok_or_else(|| "lane.claimed_private is required and must be a boolean".to_string())?;
    Ok(Lane {
        name: name.to_string(),
        plaintext,
        claimed_private,
    })
}
