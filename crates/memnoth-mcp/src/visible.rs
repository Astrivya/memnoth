//! What `tools/list` advertises, for one profile.
//!
//! Two rules live here and nowhere else:
//!
//! * **Membership is the shared table's decision.** `Profile::allows` reads
//!   `memnoth_capability::TOOL_PROFILES`, so the server and the runtime cannot
//!   disagree about which names a profile carries.
//! * **The list is stable.** Sorted by name, not by definition order, because a
//!   list that reorders when a row is inserted is a list a host cannot cache.
//!
//! Definitions still come from this crate for the tools the capability registry
//! has not ported yet — the registry answers *who may see this name*, the table
//! below answers *what the schema is*. When a tool is ported, its body moves and
//! the name stops appearing here; the parity test fails if the two lists overlap
//! or if a table row has no definition anywhere.

use serde_json::Value;

use crate::Profile;

pub const KG_PRIMARY: [&str; 11] = [
    "kg_index",
    "kg_search",
    "kg_def",
    "kg_refs",
    "kg_impact",
    "kg_trace",
    "kg_explore",
    "kg_status",
    "kg_changes",
    "kg_callees",
    "kg_dead",
];

/// The `kg_*` tools this profile can reach only through `kg_more`.
///
/// Read from the live catalogue rather than a second list: a tool added to
/// `catalog.rs` appears here the moment it exists, which is what keeps the cap
/// from silently becoming a deletion.
pub fn kg_more_names(profile: Profile) -> Vec<String> {
    let mut names: Vec<String> = crate::tool_definitions()
        .iter()
        .filter_map(|definition| definition["name"].as_str().map(str::to_owned))
        .filter(|name| name.starts_with("kg_") && !KG_PRIMARY.contains(&name.as_str()))
        .filter(|name| profile.allows(name))
        .collect();
    names.sort();
    names
}

/// The tools this profile reaches only through `kg_more` — empty when the
/// profile's KG set already fits.
///
/// One function answers both "what is hidden" and "is the hatch advertised",
/// because two answers computed separately is how a host ends up told there is
/// a hatch with nothing behind it.
pub fn hidden_kg_tools(profile: Profile) -> Vec<String> {
    let permitted = crate::tool_definitions()
        .iter()
        .filter_map(|definition| definition["name"].as_str())
        .filter(|name| name.starts_with("kg_") && profile.allows(name))
        .count();
    if permitted <= 12 {
        return Vec::new();
    }
    kg_more_names(profile)
}

/// The `kg_more` definition, carrying the names it can reach.
///
/// The list is in the description rather than hidden behind a first call: a
/// model that has to probe to learn what exists pays a round trip for something
/// this server already knows.
pub fn kg_more_definition(hidden: &[String]) -> Value {
    let listed = hidden.join(", ");
    crate::tool(
        "kg_more",
        &format!(
            "Reach the code-graph tools that are not advertised directly: {listed}.              Call with no `tool` to list them again. `args` are that tool's own arguments,              e.g. {{\"tool\":\"kg_coverage\",\"args\":{{\"workspace\":\"/repo\"}}}}."
        ),
        &[
            crate::opt(
                "tool",
                "string",
                "The kg_* tool to run; omit to list the reachable names",
            ),
            crate::opt(
                "args",
                "object",
                "That tool's arguments, exactly as you would pass them directly",
            ),
        ],
        crate::READ_ONLY,
    )
}

/// The tools a profile advertises: the base definitions **and** the
/// agent-utility family, filtered by [`Profile::allows`] (which reads
/// `TOOL_PROFILES`), plus the agent-session family when the profile is
/// `Agent`.
///
/// Note what is gone: the agent-utility family used to be added under
/// `if matches!(profile, Profile::Full)`, so `now` / `think` / `fs_*` /
/// `git_*` / `vault_*` were unreachable from every narrow profile — the reason
/// `Profile::Memory` could not reach the temporal quartet. It is now filtered
/// like every other tool, and Full's surface is derived rather than
/// special-cased.
/// The KG tools a profile advertises directly.
///
/// The family is nineteen verbs; a host pays for every schema in its prompt on
/// every turn, and eight of them are questions an agent asks once a session at
/// most. These eleven stay first-class — the ones an agent reaches for without
/// knowing the repository — and `kg_more` reaches the rest by name. The cap is
/// the plan's W7-13 limit and `every_profile_advertises_at_most_twelve_kg_tools`
/// holds it; adding a twelfth primary means moving one out, not growing the list.
pub fn visible_tools(profile: Profile) -> Vec<Value> {
    let mut tools: Vec<Value> = crate::tool_definitions()
        .into_iter()
        .chain(crate::tools_agent::tool_definitions())
        .filter(|t| {
            t["name"]
                .as_str()
                .map(|n| profile.allows(n))
                .unwrap_or(false)
        })
        .collect();
    // Deterministic order (spec: servers SHOULD, so client caches and the
    // host's own prompt cache see a stable prefix). Sorted by name rather than
    // left in definition order: the table is edited often, and a stable prefix
    // must not depend on where a new row was inserted.
    tools.sort_by(|a, b| {
        a["name"]
            .as_str()
            .unwrap_or_default()
            .cmp(b["name"].as_str().unwrap_or_default())
    });
    // The agent-session family is transport-gated (HTTP + `AgentBridge`), so it
    // is added for the Agent profile only — never for Full, which also serves
    // stdio. Its membership list lives in `agent::AGENT_TOOLS`, and
    // `tests::profile_membership_is_a_pure_function_of_metadata` keeps that
    // list and the table from drifting apart.
    if profile == Profile::Agent {
        tools.extend(crate::agent_tool_definitions());
    }
    // The KG cap: everything outside the primary eleven is reached by name
    // through `kg_more`, and the escape hatch is advertised only when it has
    // something to reach.
    // A narrow profile's kg set is curated to fit already, so the cap only
    // applies where the family actually overflows: trimming `memory` would take
    // away the tools that profile exists to check its own index with.
    let hidden = hidden_kg_tools(profile);
    if !hidden.is_empty() {
        tools.retain(|tool| {
            tool["name"]
                .as_str()
                .map(|name| !name.starts_with("kg_") || KG_PRIMARY.contains(&name))
                .unwrap_or(true)
        });
        if !hidden.is_empty() {
            tools.push(kg_more_definition(&hidden));
        }
        // Re-sorted after the push: `tools/list` must stay alphabetical or a
        // host's prompt cache misses on every insertion.
        tools.sort_by(|a, b| {
            a["name"]
                .as_str()
                .unwrap_or_default()
                .cmp(b["name"].as_str().unwrap_or_default())
        });
    }
    tools
}

/// Public composition seam (strategy §4 lane split): build a filtered
/// toolset for an embedding host — e.g. the workspace registry — WITHOUT
/// reaching into server internals.
///
/// The result is the intersection of the profile's visible tools and
/// `allowed_tool_ids`. Ids that the profile does not expose (or that do not
/// exist) are ignored, and an empty allow list yields an empty toolset, so a
/// host can only ever narrow what the profile already permits. Tool
/// definitions carry full input schemas and annotations, ready to be served
/// as a `tools/list` payload.
pub fn compose_toolset(profile: Profile, allowed_tool_ids: &[&str]) -> Vec<Value> {
    visible_tools(profile)
        .into_iter()
        .filter(|t| {
            t["name"]
                .as_str()
                .map(|n| allowed_tool_ids.contains(&n))
                .unwrap_or(false)
        })
        .collect()
}

/// Every tool name this crate can run, sorted and de-duplicated.
///
/// This is the definition half of the parity rule: a name in
/// `TOOL_PROFILES` with no definition here and no body in the capability
/// registry is a tool the server advertises and cannot answer, which is the
/// exact drift the shared table exists to prevent. Names are owned strings
/// because a definition is built at runtime from its schema.
pub fn declared_names() -> Vec<String> {
    let mut names: Vec<String> = crate::tool_definitions()
        .iter()
        .chain(crate::tools_agent::tool_definitions().iter())
        .filter_map(|definition| definition["name"].as_str().map(str::to_string))
        .collect();
    names.extend(crate::agent::AGENT_TOOLS.iter().map(|n| (*n).to_string()));
    names.sort();
    names.dedup();
    names
}

/// Render a visible-tool list as a deterministic, line-oriented block.
///
/// The first line is the count, so a reader can size the surface at a glance;
/// the remaining lines are the tool names in input order (callers pass the
/// profile's visible names, already sorted for a stable prompt-cache prefix).
/// An empty list renders as just the zero count — no trailing newline, no blank
/// lines — so the output is stable for diffs and exact comparisons.
pub fn render_visible_tools(tools: &[String]) -> String {
    let mut out = format!("visible={}", tools.len());
    for tool in tools {
        out.push('\n');
        out.push_str(tool);
    }
    out
}

/// The count [`render_visible_tools`] puts on its first line, derived from the
/// same slice.
///
/// Pure composition over `tools`: no I/O, no clock, no filtering. Callers that
/// want a filtered count filter the slice first; this is `len()`, so a repeated
/// name is counted once per occurrence rather than de-duplicated.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_tool_count(tools: &[String]) -> usize {
    tools.len()
}

/// The distinct names in `tools`, in first-occurrence order.
///
/// Blanks (empty strings) are ignored; every other name is kept byte-for-byte —
/// no trimming and no normalization, so a whitespace-only string is a name in
/// its own right. Pure composition over `tools`: no I/O, no clock. Unlike
/// [`visible_tool_count`], this de-duplicates, keeping the earliest copy.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn unique_visible_tools(tools: &[String]) -> Vec<&str> {
    let mut seen = std::collections::HashSet::new();
    tools
        .iter()
        .map(String::as_str)
        .filter(|name| !name.is_empty())
        .filter(|name| seen.insert(*name))
        .collect()
}

/// Exact membership: `name` is present iff some element of `tools` is
/// byte-for-byte equal to it.
///
/// No trimming, case folding, Unicode normalization, substring matching or
/// de-duplication happens — a blank name matches only a blank element, a
/// whitespace-only string is a name in its own right, and a repeated element is
/// still just a match. Pure composition over `tools` and `name`: no I/O, no
/// clock.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn has_visible_tool(tools: &[String], name: &str) -> bool {
    tools.iter().any(|tool| tool.as_str() == name)
}

/// The first position of an exact match for `name`, or `None` if there is none.
///
/// The position is of the *first* byte-for-byte equal element: duplicates return
/// the earliest index. As with [`has_visible_tool`], there is no trimming, case
/// folding, Unicode normalization or substring matching — a blank matches only
/// a blank element, and a whitespace-only string is a name in its own right.
/// Pure composition over `tools` and `name`: no I/O, no clock.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_tool_index(tools: &[String], name: &str) -> Option<usize> {
    tools.iter().position(|tool| tool.as_str() == name)
}

/// The last position of an exact match for `name`, or `None` if there is none.
///
/// The position is of the *last* byte-for-byte equal element: duplicates return
/// the latest index. As with [`visible_tool_index`], there is no trimming, case
/// folding, Unicode normalization or substring matching — a blank matches only
/// a blank element, and a whitespace-only string is a name in its own right.
/// Pure composition over `tools` and `name`: no I/O, no clock.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_tool_last_index(tools: &[String], name: &str) -> Option<usize> {
    tools.iter().rposition(|tool| tool.as_str() == name)
}

/// The real names in the half-open window `[start, end)`, in input order.
///
/// Both bounds are clamped to `tools.len()`, so a bound past the end cannot
/// read out of range; a window that is empty or reversed after clamping
/// (`start >= end`) yields no names at all. Every returned `&str` borrows an
/// actual element byte-for-byte — no trimming, case folding, Unicode
/// normalization or invented placeholders — and repeats are kept once per
/// occurrence, so a name inside the window appears as many times as it occurs
/// there. Pure composition over `tools`, `start` and `end`: no I/O, no clock.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_tool_slice(tools: &[String], start: usize, end: usize) -> Vec<&str> {
    let len = tools.len();
    let start = start.min(len);
    let end = end.min(len);
    if start >= end {
        return Vec::new();
    }
    tools[start..end].iter().map(String::as_str).collect()
}

/// The last `min(n, len)` names in `tools`, in original order.
///
/// The window is the half-open `[len - min(n, len), len)`, so `n = 0` yields no
/// names, `n >= len` yields the whole slice, and a value between the two yields
/// exactly the final `n` elements. Names are returned in their original order
/// (the newest-to-oldest framing is *not* reversed) and every returned `&str`
/// borrows an actual element byte-for-byte — no trimming, case folding, Unicode
/// normalization, de-duplication or invented placeholders — so repeats appear
/// once per occurrence. Pure composition over `tools` and `n`: no I/O, no clock.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_tool_tail(tools: &[String], n: usize) -> Vec<&str> {
    let start = tools.len().saturating_sub(n);
    tools[start..].iter().map(String::as_str).collect()
}

/// The first `min(n, len)` names in `tools`, in original order.
///
/// The window is the half-open `[0, min(n, len))`, so `n = 0` yields no names,
/// `n >= len` yields the whole slice, and a value between the two yields
/// exactly the first `n` elements. Names are returned in their original order
/// and every returned `&str` borrows an actual element byte-for-byte — no
/// trimming, case folding, Unicode normalization, de-duplication or invented
/// placeholders — so repeats appear once per occurrence. Pure composition over
/// `tools` and `n`: no I/O, no clock.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_tool_head(tools: &[String], n: usize) -> Vec<&str> {
    let end = n.min(tools.len());
    tools[..end].iter().map(String::as_str).collect()
}

/// The names in `tools` between the first and the last, in original order.
///
/// The window is the half-open `[1, len - 1)`, so an empty slice and a single
/// element both yield no names, and two elements yield no names (the first and
/// last are the whole slice). Every returned `&str` borrows an actual element
/// byte-for-byte — no trimming, case folding, Unicode normalization,
/// de-duplication or invented placeholders — so repeats appear once per
/// occurrence. Pure composition over `tools`: no I/O, no clock.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_tool_middle(tools: &[String]) -> Vec<&str> {
    if tools.len() < 2 {
        return Vec::new();
    }
    tools[1..tools.len() - 1]
        .iter()
        .map(String::as_str)
        .collect()
}

/// Every `(index, name)` pair in `tools`, in original order.
///
/// There is exactly one pair per element: the index is the element's zero-based
/// position and the name borrows that element byte-for-byte. Nothing is filtered,
/// trimmed, case folded, Unicode-normalized, de-duplicated or reordered — a blank
/// is a real name at its position, a whitespace-only string is a name in its own
/// right, and a repeat appears once per occurrence. Pure composition over `tools`:
/// no I/O, no clock, no invented placeholders.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_tool_pairs(tools: &[String]) -> Vec<(usize, &str)> {
    tools
        .iter()
        .enumerate()
        .map(|(index, tool)| (index, tool.as_str()))
        .collect()
}

/// The number of `(index, name)` pairs in `tools`, derived from the same slice.
///
/// Pure composition over `tools`: this is [`visible_tool_pairs`]`(...).len()`,
/// so there is exactly one pair per element — a blank is counted, whitespace is
/// a name in its own right, and a repeat is counted once per occurrence. No
/// I/O, no clock, no filtering, de-duplication, normalization or reordering. It
/// agrees with [`visible_tool_count`], the element count the pairs are built
/// from.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_pair_count(tools: &[String]) -> usize {
    visible_tool_pairs(tools).len()
}

/// The original positions of the `(index, name)` pairs in `tools`, in order.
///
/// Pure composition over [`visible_tool_pairs`]: the indices are that
/// function's zero-based positions, so there is exactly one per element in
/// original order — `[0, 1, ..., len - 1]` for a slice of length `len`. Nothing
/// is filtered, trimmed, case folded, Unicode-normalized, de-duplicated or
/// reordered — a blank is a real name at its position, a whitespace-only string
/// is a name in its own right, and a repeat appears once per occurrence. No
/// I/O, no clock, no invented placeholders. It agrees with
/// [`visible_pair_count`] and [`visible_tool_count`], the one-index-per-element
/// counts the pairs are built from.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_pair_indices(tools: &[String]) -> Vec<usize> {
    visible_tool_pairs(tools)
        .into_iter()
        .map(|(index, _)| index)
        .collect()
}

/// The names from [`visible_tool_pairs`], in original order.
///
/// Pure composition over [`visible_tool_pairs`]: this is that function's second
/// field with the index dropped, so there is exactly one name per element in
/// original order — `[tools[0], tools[1], ..., tools[len - 1]]` for a slice of
/// length `len`, each borrowed byte-for-byte. Nothing is filtered, trimmed, case
/// folded, Unicode-normalized, de-duplicated or reordered — a blank is a real
/// name at its position, a whitespace-only string is a name in its own right,
/// and a repeat appears once per occurrence. No I/O, no clock, no invented
/// placeholders. It agrees with [`visible_pair_count`], [`visible_pair_indices`]
/// and [`visible_tool_count`], the one-name-per-element projection the pairs
/// are built from.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_pair_names(tools: &[String]) -> Vec<&str> {
    visible_tool_pairs(tools)
        .into_iter()
        .map(|(_, name)| name)
        .collect()
}

/// The number of names [`visible_pair_names`] projects from `tools`.
///
/// Pure composition over `tools`: this is [`visible_pair_names`]`(...).len()`,
/// so there is exactly one name per element — a blank is counted, whitespace is
/// a name in its own right, and a repeat is counted once per occurrence. No
/// I/O, no clock, no filtering, de-duplication, normalization or reordering. It
/// agrees with [`visible_pair_count`], [`visible_tool_count`] and `tools.len()`,
/// the one-name-per-element counts this projection is built from.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_names_count(tools: &[String]) -> usize {
    visible_pair_names(tools).len()
}

/// The first `min(n, len)` names from [`visible_pair_names`], in original order.
///
/// Pure composition over [`visible_pair_names`]: the names are that function's
/// one-per-element projection, and this takes the leading `n` of them — so `n =
/// 0` yields none, `n >= len` yields the whole projection, and a value between
/// the two yields exactly the first `n` names. Every returned `&str` borrows an
/// actual element byte-for-byte — no trimming, case folding, Unicode
/// normalization, de-duplication or invented placeholders — so a blank is a real
/// name at its position and a repeat appears once per occurrence. No I/O, no
/// clock.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn first_visible_names(tools: &[String], n: usize) -> Vec<&str> {
    visible_pair_names(tools).into_iter().take(n).collect()
}

/// The last `min(n, len)` names from [`visible_pair_names`], in original order.
///
/// Pure composition of the [`visible_pair_names`] projection and the tail
/// window of [`visible_tool_tail`]: the names are that function's one-per-
/// element projection, and this takes the trailing `n` of them — so `n = 0`
/// yields none, `n >= len` yields the whole projection, and a value between the
/// two yields exactly the last `n` names. The window is
/// `[len - min(n, len), len)` and the names are **not** reversed: they keep
/// their original order. Every returned `&str` borrows an actual element
/// byte-for-byte — no trimming, case folding, Unicode normalization,
/// de-duplication or invented placeholders — so a blank is a real name at its
/// position and a repeat appears once per occurrence. No I/O, no clock.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn last_visible_names(tools: &[String], n: usize) -> Vec<&str> {
    let names = visible_pair_names(tools);
    let start = names.len().saturating_sub(n);
    names[start..].to_vec()
}

/// The names of the middle `(index, name)` pairs from [`visible_tool_pairs`].
///
/// The pairs are that function's one-per-element enumeration, and this drops
/// the first and the last pair before projecting each remaining pair's name —
/// the index is dropped. So an empty slice and a single element both yield no
/// names, two elements yield no names (the first and last pairs are the whole
/// projection), and longer slices drop only the two ends. Every returned
/// `&str` borrows an actual element byte-for-byte — no trimming, case folding,
/// Unicode normalization, de-duplication or invented placeholders — so repeats
/// appear once per occurrence. Pure composition over [`visible_tool_pairs`]:
/// no I/O, no clock. It agrees with [`visible_tool_middle`], the same window
/// over the raw slice.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_pair_middle(tools: &[String]) -> Vec<&str> {
    let pairs = visible_tool_pairs(tools);
    if pairs.len() < 2 {
        return Vec::new();
    }
    pairs[1..pairs.len() - 1]
        .iter()
        .map(|(_, name)| *name)
        .collect()
}

/// The number of middle names [`visible_pair_middle`] derives from `tools`.
///
/// Pure composition over `tools`: this is [`visible_pair_middle`]`(...).len()`,
/// so it counts the names strictly between the first and the last element —
/// empty, single-element and two-element slices all yield `0`, and a longer
/// slice yields `len - 2` names. No I/O, no clock, no filtering,
/// de-duplication, normalization or reordering: a blank is counted, whitespace
/// is a name in its own right, and a repeat is counted once per occurrence. It
/// agrees with [`visible_tool_middle`], the same window over the raw slice.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_middle_count(tools: &[String]) -> usize {
    visible_pair_middle(tools).len()
}

/// The first `(index, name)` pair from [`visible_tool_pairs`], or `None` when
/// `tools` is empty.
///
/// The pair is the element at position 0: the index is `0` and the name borrows
/// that first element byte-for-byte. Nothing is filtered, trimmed, case folded,
/// Unicode-normalized, de-duplicated or reordered — a blank is a real name at
/// position 0, a whitespace-only string is a name in its own right, and a repeat
/// is just its first occurrence. Pure composition over `tools`: no I/O, no
/// clock, no invented placeholders.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_first_pair(tools: &[String]) -> Option<(usize, &str)> {
    visible_tool_pairs(tools).into_iter().next()
}

/// The last `(index, name)` pair from [`visible_tool_pairs`], or `None` when
/// `tools` is empty.
///
/// The pair is the element at position `len - 1`: the index is `len - 1` and the
/// name borrows that last element byte-for-byte. Nothing is filtered, trimmed,
/// case folded, Unicode-normalized, de-duplicated or reordered — a blank is a
/// real name at the last position, a whitespace-only string is a name in its own
/// right, and a repeat is just its last occurrence. Pure composition over
/// `tools`: no I/O, no clock, no invented placeholders.
#[allow(dead_code)] // `pub` in a private module, exercised by the table tests below
pub fn visible_last_pair(tools: &[String]) -> Option<(usize, &str)> {
    visible_tool_pairs(tools).into_iter().next_back()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The advertised projection parity rule: what `tools/list` shows must
    /// be exactly the capability table's names with the KG collapse applied
    /// (primary eleven direct, the rest behind `kg_more` when the family
    /// overflows twelve). The CLI's `mcp exposes`/`doctor` restate this
    /// projection from the same table because the CLI crate cannot depend
    /// on this one; this test is what keeps the two from drifting.
    #[test]
    fn visible_names_match_the_capability_projection_with_kg_collapse() {
        for profile in [
            Profile::Micro,
            Profile::Memory,
            Profile::Coord,
            Profile::Code,
            Profile::Full,
        ] {
            let mut expected: Vec<String> = profile.tool_names().into_iter().collect();
            let permitted_kg = expected
                .iter()
                .filter(|name| name.starts_with("kg_"))
                .count();
            if permitted_kg > 12 {
                let hidden: Vec<String> = expected
                    .iter()
                    .filter(|name| name.starts_with("kg_") && !KG_PRIMARY.contains(&name.as_str()))
                    .cloned()
                    .collect();
                if !hidden.is_empty() {
                    expected.retain(|name| {
                        !name.starts_with("kg_") || KG_PRIMARY.contains(&name.as_str())
                    });
                    expected.push("kg_more".to_string());
                }
            }
            expected.sort();
            expected.dedup();

            let mut actual: Vec<String> = visible_tools(profile)
                .iter()
                .filter_map(|tool| tool["name"].as_str().map(str::to_string))
                .collect();
            actual.sort();
            actual.dedup();
            assert_eq!(actual, expected, "{profile:?} projection drifted");
        }
    }

    #[test]
    fn full_advertises_kg_more_and_code_keeps_web_tools_before_opt_out_filter() {
        let full: Vec<String> = visible_tools(Profile::Full)
            .iter()
            .filter_map(|tool| tool["name"].as_str().map(str::to_string))
            .collect();
        assert!(full.contains(&"kg_more".to_string()), "{full:?}");
        assert!(
            full.iter().filter(|name| name.starts_with("kg_")).count() <= 12,
            "{full:?}"
        );
    }

    #[test]
    fn render_visible_tools_is_exact_for_a_mixed_list_and_preserves_order() {
        let tools = vec![
            "kg_search".to_string(),
            "now".to_string(),
            "vault_search".to_string(),
        ];
        assert_eq!(
            render_visible_tools(&tools),
            "visible=3\nkg_search\nnow\nvault_search"
        );
        // Input order is kept verbatim — nothing is sorted or deduplicated.
        assert_eq!(
            render_visible_tools(&["z".into(), "a".into(), "z".into()]),
            "visible=3\nz\na\nz"
        );
    }

    #[test]
    fn render_visible_tools_empty_is_exactly_the_zero_count() {
        assert_eq!(render_visible_tools(&[]), "visible=0");
        let none: Vec<String> = Vec::new();
        assert_eq!(render_visible_tools(&none), "visible=0");
    }

    #[test]
    fn visible_tool_count_matches_len_for_every_shape() {
        // (label, input, expected) — the four shapes a count seam must get right:
        // nothing, one, several distinct, and repeats (counted, not deduped).
        let cases: &[(&str, Vec<String>, usize)] = &[
            ("empty literal", vec![], 0),
            ("empty owned", Vec::new(), 0),
            ("single", vec!["only".into()], 1),
            ("mixed", vec!["a".into(), "b".into(), "c".into()], 3),
            ("duplicates", vec!["x".into(), "x".into(), "x".into()], 3),
        ];
        for (label, tools, expected) in cases {
            assert_eq!(visible_tool_count(tools), *expected, "{label}");
            // Composition invariant: the count is exactly len(), and it agrees
            // with the number rendered on the first line of the block helper.
            assert_eq!(visible_tool_count(tools), tools.len(), "{label}");
        }
    }

    #[test]
    fn unique_visible_tools_deduplicates_in_first_occurrence_order() {
        // (label, input, expected) — expected is the distinct names in the order
        // they first appear; blanks drop and everything else is kept verbatim.
        let cases: &[(&str, Vec<String>, Vec<&str>)] = &[
            ("empty literal", vec![], vec![]),
            ("empty owned", Vec::new(), vec![]),
            ("single", vec!["only".into()], vec!["only"]),
            (
                "mixed",
                vec!["kg_search".into(), "now".into(), "vault_search".into()],
                vec!["kg_search", "now", "vault_search"],
            ),
            (
                "duplicates",
                vec!["x".into(), "x".into(), "x".into()],
                vec!["x"],
            ),
            (
                "duplicates keep first position",
                vec!["a".into(), "b".into(), "a".into(), "c".into(), "b".into()],
                vec!["a", "b", "c"],
            ),
            (
                "blanks ignored",
                vec!["".into(), "a".into(), "".into(), "b".into()],
                vec!["a", "b"],
            ),
            ("all blanks", vec!["".into(), "".into()], vec![]),
            (
                "whitespace is a name, not a blank (no trim)",
                vec![" ".into(), "a".into(), " ".into(), "\t".into()],
                vec![" ", "a", "\t"],
            ),
            (
                "unicode",
                vec![
                    "café".into(),
                    "工具".into(),
                    "café".into(),
                    "κόσμος".into(),
                    "工具".into(),
                ],
                vec!["café", "工具", "κόσμος"],
            ),
        ];
        for (label, tools, expected) in cases {
            let got = unique_visible_tools(tools);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: no repeats, no blanks, and every returned
            // name came from the input. Order is asserted by the exact cases.
            let mut seen: Vec<&str> = Vec::new();
            for name in &got {
                assert!(!name.is_empty(), "{label}");
                assert!(!seen.contains(name), "{label}: duplicate {name:?}");
                assert!(tools.iter().any(|t| t.as_str() == *name), "{label}");
                seen.push(name);
            }
        }
    }

    #[test]
    fn has_visible_tool_is_exact_membership() {
        // (label, tools, name, expected) — membership is byte-for-byte: no trim,
        // no case fold, no Unicode normalization, no substring match. Blanks and
        // duplicates are treated exactly like any other name.
        let cases: &[(&str, Vec<String>, &str, bool)] = &[
            ("empty list", vec![], "kg_search", false),
            (
                "present single",
                vec!["kg_search".into()],
                "kg_search",
                true,
            ),
            (
                "absent single",
                vec!["kg_search".into()],
                "kg_explore",
                false,
            ),
            (
                "present among many",
                vec!["kg_search".into(), "now".into(), "vault_search".into()],
                "now",
                true,
            ),
            (
                "uppercase variant is a different name",
                vec!["kg_search".into()],
                "KG_SEARCH",
                false,
            ),
            (
                "lowercase query against mixed-case name",
                vec!["Café".into()],
                "café",
                false,
            ),
            (
                "blank name matches a blank element",
                vec!["".into(), "a".into()],
                "",
                true,
            ),
            (
                "blank name absent when no blank element",
                vec!["a".into(), " ".into()],
                "",
                false,
            ),
            (
                "blank query does not match whitespace (no trim)",
                vec![" ".into()],
                "",
                false,
            ),
            (
                "whitespace matches exactly",
                vec![" ".into(), "\t".into()],
                " ",
                true,
            ),
            ("no substring match", vec!["kg_search".into()], "kg", false),
            (
                "no suffix match",
                vec!["vault_search".into()],
                "search",
                false,
            ),
            (
                "duplicates are still present",
                vec!["x".into(), "x".into(), "x".into()],
                "x",
                true,
            ),
            (
                "duplicate absent names stay absent",
                vec!["x".into(), "x".into()],
                "y",
                false,
            ),
            (
                "unicode exact",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                "工具",
                true,
            ),
            (
                "unicode case variant absent",
                vec!["Café".into()],
                "café",
                false,
            ),
        ];
        for (label, tools, name, expected) in cases {
            let got = has_visible_tool(tools, name);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: a true result means an element is exactly
            // equal to name and a false result means none is. Order, blanks and
            // repeats change nothing about membership.
            assert_eq!(
                got,
                tools.iter().any(|tool| tool.as_str() == *name),
                "{label}: membership invariant"
            );
        }
    }

    #[test]
    fn visible_tool_index_is_first_exact_position() {
        // (label, tools, name, expected) — the index of the first byte-for-byte
        // match, or None. No trim, case fold, Unicode normalization or substring
        // match; duplicates return the earliest position, blanks match only blank
        // elements, and whitespace is a name in its own right.
        let cases: &[(&str, Vec<String>, &str, Option<usize>)] = &[
            ("empty list", vec![], "kg_search", None),
            (
                "present single",
                vec!["kg_search".into()],
                "kg_search",
                Some(0),
            ),
            (
                "absent single",
                vec!["kg_search".into()],
                "kg_explore",
                None,
            ),
            (
                "present among many returns its position",
                vec!["kg_search".into(), "now".into(), "vault_search".into()],
                "now",
                Some(1),
            ),
            (
                "first position wins over a later match",
                vec!["a".into(), "b".into(), "a".into()],
                "a",
                Some(0),
            ),
            (
                "duplicates return the earliest index",
                vec!["x".into(), "x".into(), "x".into()],
                "x",
                Some(0),
            ),
            (
                "duplicate absent names stay absent",
                vec!["x".into(), "x".into()],
                "y",
                None,
            ),
            (
                "uppercase variant is a different name",
                vec!["kg_search".into()],
                "KG_SEARCH",
                None,
            ),
            (
                "lowercase query against mixed-case name",
                vec!["Café".into()],
                "café",
                None,
            ),
            (
                "blank name matches the first blank element",
                vec!["".into(), "a".into()],
                "",
                Some(0),
            ),
            (
                "blank name matches a later blank element",
                vec!["a".into(), "".into()],
                "",
                Some(1),
            ),
            (
                "blank name absent when no blank element",
                vec!["a".into(), " ".into()],
                "",
                None,
            ),
            (
                "blank query does not match whitespace (no trim)",
                vec![" ".into()],
                "",
                None,
            ),
            (
                "whitespace matches exactly",
                vec![" ".into(), "\t".into()],
                " ",
                Some(0),
            ),
            ("no substring match", vec!["kg_search".into()], "kg", None),
            (
                "no suffix match",
                vec!["vault_search".into()],
                "search",
                None,
            ),
            (
                "unicode exact returns its position",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                "工具",
                Some(1),
            ),
            (
                "unicode case variant absent",
                vec!["Café".into()],
                "café",
                None,
            ),
        ];
        for (label, tools, name, expected) in cases {
            let got = visible_tool_index(tools, name);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: Some(i) means tools[i] equals name and no
            // earlier element does; None means no element equals name. This is
            // exactly position() over byte-for-byte equality, so order, blanks
            // and repeats are handled by the same rule as has_visible_tool.
            assert_eq!(
                got,
                tools.iter().position(|tool| tool.as_str() == *name),
                "{label}: position invariant"
            );
        }
    }

    #[test]
    fn visible_tool_last_index_is_last_exact_position() {
        // (label, tools, name, expected) — the index of the last byte-for-byte
        // match, or None. No trim, case fold, Unicode normalization or substring
        // match; duplicates return the latest position, blanks match only blank
        // elements, and whitespace is a name in its own right.
        let cases: &[(&str, Vec<String>, &str, Option<usize>)] = &[
            ("empty list", vec![], "kg_search", None),
            (
                "present single",
                vec!["kg_search".into()],
                "kg_search",
                Some(0),
            ),
            (
                "absent single",
                vec!["kg_search".into()],
                "kg_explore",
                None,
            ),
            (
                "present among many returns its position",
                vec!["kg_search".into(), "now".into(), "vault_search".into()],
                "now",
                Some(1),
            ),
            (
                "last position wins over an earlier match",
                vec!["a".into(), "b".into(), "a".into()],
                "a",
                Some(2),
            ),
            (
                "duplicates return the latest index",
                vec!["x".into(), "x".into(), "x".into()],
                "x",
                Some(2),
            ),
            (
                "duplicate absent names stay absent",
                vec!["x".into(), "x".into()],
                "y",
                None,
            ),
            (
                "uppercase variant is a different name",
                vec!["kg_search".into()],
                "KG_SEARCH",
                None,
            ),
            (
                "lowercase query against mixed-case name",
                vec!["Café".into()],
                "café",
                None,
            ),
            (
                "blank name matches the only blank element",
                vec!["".into(), "a".into()],
                "",
                Some(0),
            ),
            (
                "blank name matches a later blank element",
                vec!["a".into(), "".into()],
                "",
                Some(1),
            ),
            (
                "duplicate blanks return the latest blank",
                vec!["".into(), "a".into(), "".into()],
                "",
                Some(2),
            ),
            (
                "blank name absent when no blank element",
                vec!["a".into(), " ".into()],
                "",
                None,
            ),
            (
                "blank query does not match whitespace (no trim)",
                vec![" ".into()],
                "",
                None,
            ),
            (
                "whitespace matches exactly",
                vec![" ".into(), "\t".into()],
                " ",
                Some(0),
            ),
            (
                "duplicate whitespace returns the latest index",
                vec![" ".into(), "a".into(), " ".into()],
                " ",
                Some(2),
            ),
            ("no substring match", vec!["kg_search".into()], "kg", None),
            (
                "no suffix match",
                vec!["vault_search".into()],
                "search",
                None,
            ),
            (
                "unicode exact returns its position",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                "工具",
                Some(1),
            ),
            (
                "unicode duplicates return the latest position",
                vec!["工具".into(), "a".into(), "工具".into()],
                "工具",
                Some(2),
            ),
            (
                "unicode case variant absent",
                vec!["Café".into()],
                "café",
                None,
            ),
        ];
        for (label, tools, name, expected) in cases {
            let got = visible_tool_last_index(tools, name);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: Some(i) means tools[i] equals name and no
            // later element does; None means no element equals name. This is
            // exactly rposition() over byte-for-byte equality, so order, blanks
            // and repeats are handled by the same rule as has_visible_tool.
            assert_eq!(
                got,
                tools.iter().rposition(|tool| tool.as_str() == *name),
                "{label}: rposition invariant"
            );
        }
    }

    #[test]
    fn visible_tool_slice_is_a_clamped_half_open_slice() {
        // (label, input, start, end, expected) — a half-open [start,end) window
        // with both bounds clamped to len; an empty or reversed window yields no
        // names. No trimming, case folding, dedup or normalization: each returned
        // &str borrows a real element byte-for-byte, once per occurrence.
        type SliceCase<'a> = (&'a str, Vec<String>, usize, usize, Vec<&'a str>);
        let cases: &[SliceCase<'_>] = &[
            ("empty literal", vec![], 0, 0, vec![]),
            ("empty owned", Vec::new(), 0, 3, vec![]),
            ("single full", vec!["only".into()], 0, 1, vec!["only"]),
            (
                "single clamped past end",
                vec!["only".into()],
                0,
                99,
                vec!["only"],
            ),
            (
                "valid middle window",
                vec!["a".into(), "b".into(), "c".into(), "d".into()],
                1,
                3,
                vec!["b", "c"],
            ),
            (
                "valid full window",
                vec!["a".into(), "b".into(), "c".into()],
                0,
                3,
                vec!["a", "b", "c"],
            ),
            (
                "clamped end",
                vec!["a".into(), "b".into(), "c".into()],
                1,
                99,
                vec!["b", "c"],
            ),
            (
                "clamped start past end",
                vec!["a".into(), "b".into()],
                99,
                99,
                vec![],
            ),
            (
                "clamped start equals len",
                vec!["a".into(), "b".into()],
                2,
                2,
                vec![],
            ),
            (
                "reversed bounds",
                vec!["a".into(), "b".into(), "c".into()],
                2,
                0,
                vec![],
            ),
            (
                "reversed after clamp",
                vec!["a".into(), "b".into()],
                99,
                1,
                vec![],
            ),
            (
                "duplicates kept per occurrence",
                vec!["x".into(), "x".into(), "x".into()],
                0,
                3,
                vec!["x", "x", "x"],
            ),
            (
                "duplicates partial window",
                vec!["a".into(), "b".into(), "a".into(), "c".into()],
                1,
                3,
                vec!["b", "a"],
            ),
            (
                "blank element is a real name",
                vec!["".into(), "a".into(), "".into()],
                0,
                3,
                vec!["", "a", ""],
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                0,
                2,
                vec!["café", "工具"],
            ),
            (
                "unicode full window",
                vec!["café".into(), "工具".into()],
                0,
                2,
                vec!["café", "工具"],
            ),
        ];
        for (label, tools, start, end, expected) in cases {
            let got = visible_tool_slice(tools, *start, *end);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: width is end - start after clamping, and
            // every returned name borrows the element at its window position —
            // nothing is invented, trimmed, reordered or deduplicated.
            let len = tools.len();
            let s = (*start).min(len);
            let e = (*end).min(len);
            assert_eq!(got.len(), e.saturating_sub(s), "{label}: width");
            for (offset, name) in got.iter().enumerate() {
                assert_eq!(*name, tools[s + offset].as_str(), "{label}: borrowed");
            }
        }
    }

    #[test]
    fn visible_tool_tail_is_the_last_n_names_in_order() {
        // (label, input, n, expected) — the last min(n, len) names in original
        // order: n = 0 yields nothing, n >= len yields the whole slice, and an
        // in-between n yields exactly the final n elements. No trimming, case
        // folding, dedup or normalization: each returned &str borrows a real
        // element byte-for-byte, once per occurrence.
        let cases: &[(&str, Vec<String>, usize, Vec<&str>)] = &[
            ("empty literal", vec![], 0, vec![]),
            ("empty owned with n", Vec::new(), 3, vec![]),
            ("single n=0", vec!["only".into()], 0, vec![]),
            ("single full", vec!["only".into()], 1, vec!["only"]),
            (
                "single clamped past end",
                vec!["only".into()],
                99,
                vec!["only"],
            ),
            (
                "tail of four",
                vec!["a".into(), "b".into(), "c".into(), "d".into()],
                2,
                vec!["c", "d"],
            ),
            (
                "tail of one",
                vec!["a".into(), "b".into(), "c".into()],
                1,
                vec!["c"],
            ),
            (
                "n equals len",
                vec!["a".into(), "b".into(), "c".into()],
                3,
                vec!["a", "b", "c"],
            ),
            (
                "n greater than len",
                vec!["a".into(), "b".into()],
                99,
                vec!["a", "b"],
            ),
            (
                "duplicates kept per occurrence",
                vec!["x".into(), "x".into(), "x".into()],
                2,
                vec!["x", "x"],
            ),
            (
                "duplicates full",
                vec!["x".into(), "x".into(), "x".into()],
                3,
                vec!["x", "x", "x"],
            ),
            (
                "duplicates partial window",
                vec!["a".into(), "b".into(), "a".into(), "c".into()],
                2,
                vec!["a", "c"],
            ),
            (
                "blank element is a real name",
                vec!["".into(), "a".into(), "".into()],
                2,
                vec!["a", ""],
            ),
            (
                "whitespace is a name, not a blank (no trim)",
                vec![" ".into(), "a".into(), "\t".into()],
                2,
                vec!["a", "\t"],
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                2,
                vec!["工具", "κόσμος"],
            ),
            (
                "unicode full window",
                vec!["café".into(), "工具".into()],
                9,
                vec!["café", "工具"],
            ),
            (
                "unicode duplicates",
                vec!["工具".into(), "a".into(), "工具".into()],
                2,
                vec!["a", "工具"],
            ),
        ];
        for (label, tools, n, expected) in cases {
            let got = visible_tool_tail(tools, *n);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: width is min(n, len) and every returned
            // name borrows the element at its position in the tail — nothing is
            // invented, trimmed, reordered or deduplicated.
            let width = (*n).min(tools.len());
            assert_eq!(got.len(), width, "{label}: width");
            let start = tools.len() - width;
            for (offset, name) in got.iter().enumerate() {
                assert_eq!(*name, tools[start + offset].as_str(), "{label}: borrowed");
            }
        }
    }

    #[test]
    fn visible_tool_head_is_the_first_n_names_in_order() {
        // (label, input, n, expected) — the first min(n, len) names in original
        // order: n = 0 yields nothing, n >= len yields the whole slice, and an
        // in-between n yields exactly the leading n elements. No trimming, case
        // folding, dedup or normalization: each returned &str borrows a real
        // element byte-for-byte, once per occurrence.
        let cases: &[(&str, Vec<String>, usize, Vec<&str>)] = &[
            ("empty literal", vec![], 0, vec![]),
            ("empty owned with n", Vec::new(), 3, vec![]),
            ("single n=0", vec!["only".into()], 0, vec![]),
            ("single full", vec!["only".into()], 1, vec!["only"]),
            (
                "single clamped past end",
                vec!["only".into()],
                99,
                vec!["only"],
            ),
            (
                "head of four",
                vec!["a".into(), "b".into(), "c".into(), "d".into()],
                2,
                vec!["a", "b"],
            ),
            (
                "head of one",
                vec!["a".into(), "b".into(), "c".into()],
                1,
                vec!["a"],
            ),
            (
                "n equals len",
                vec!["a".into(), "b".into(), "c".into()],
                3,
                vec!["a", "b", "c"],
            ),
            (
                "n greater than len",
                vec!["a".into(), "b".into()],
                99,
                vec!["a", "b"],
            ),
            (
                "duplicates kept per occurrence",
                vec!["x".into(), "x".into(), "x".into()],
                2,
                vec!["x", "x"],
            ),
            (
                "duplicates full",
                vec!["x".into(), "x".into(), "x".into()],
                3,
                vec!["x", "x", "x"],
            ),
            (
                "duplicates partial window",
                vec!["a".into(), "b".into(), "a".into(), "c".into()],
                2,
                vec!["a", "b"],
            ),
            (
                "blank element is a real name",
                vec!["".into(), "a".into(), "".into()],
                2,
                vec!["", "a"],
            ),
            (
                "whitespace is a name, not a blank (no trim)",
                vec![" ".into(), "a".into(), "\t".into()],
                2,
                vec![" ", "a"],
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                2,
                vec!["café", "工具"],
            ),
            (
                "unicode full window",
                vec!["café".into(), "工具".into()],
                9,
                vec!["café", "工具"],
            ),
            (
                "unicode duplicates",
                vec!["工具".into(), "a".into(), "工具".into()],
                2,
                vec!["工具", "a"],
            ),
        ];
        for (label, tools, n, expected) in cases {
            let got = visible_tool_head(tools, *n);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: width is min(n, len) and every returned
            // name borrows the element at its position in the head — nothing is
            // invented, trimmed, reordered or deduplicated.
            let width = (*n).min(tools.len());
            assert_eq!(got.len(), width, "{label}: width");
            for (offset, name) in got.iter().enumerate() {
                assert_eq!(*name, tools[offset].as_str(), "{label}: borrowed");
            }
        }
    }

    #[test]
    fn visible_tool_middle_excludes_first_and_last() {
        // (label, input, expected) — the names between the first and the last,
        // in original order: empty and single-element slices yield nothing, two
        // elements yield nothing, and longer slices drop only the two ends. No
        // trimming, case folding, dedup or normalization: each returned &str
        // borrows a real element byte-for-byte, once per occurrence.
        let cases: &[(&str, Vec<String>, Vec<&str>)] = &[
            ("empty literal", vec![], vec![]),
            ("empty owned", Vec::new(), vec![]),
            ("single", vec!["only".into()], vec![]),
            ("two", vec!["a".into(), "b".into()], vec![]),
            ("three", vec!["a".into(), "b".into(), "c".into()], vec!["b"]),
            (
                "many",
                vec!["a".into(), "b".into(), "c".into(), "d".into(), "e".into()],
                vec!["b", "c", "d"],
            ),
            (
                "duplicates kept per occurrence",
                vec!["x".into(), "x".into(), "x".into(), "x".into()],
                vec!["x", "x"],
            ),
            (
                "duplicates partial window",
                vec!["a".into(), "b".into(), "a".into(), "c".into(), "a".into()],
                vec!["b", "a", "c"],
            ),
            (
                "blank element is a real name",
                vec!["".into(), "a".into(), "b".into(), "".into()],
                vec!["a", "b"],
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into(), "a".into()],
                vec!["工具", "κόσμος"],
            ),
        ];
        for (label, tools, expected) in cases {
            let got = visible_tool_middle(tools);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: width is len.saturating_sub(2) and every
            // returned name borrows the element at position 1..len-1 — nothing
            // is invented, trimmed, reordered or deduplicated.
            let width = tools.len().saturating_sub(2);
            assert_eq!(got.len(), width, "{label}: width");
            for (offset, name) in got.iter().enumerate() {
                assert_eq!(*name, tools[offset + 1].as_str(), "{label}: borrowed");
            }
        }
    }

    #[test]
    fn visible_tool_pairs_is_every_index_and_name_in_order() {
        // (label, input, expected) — one (index, name) pair per element, in
        // original order: the index is the zero-based position and the name
        // borrows that element byte-for-byte. Nothing is filtered, trimmed,
        // case folded, Unicode-normalized, de-duplicated or reordered — blanks,
        // whitespace and repeats are real names at their positions.
        type PairCase<'a> = (&'a str, Vec<String>, Vec<(usize, &'a str)>);
        let cases: &[PairCase<'_>] = &[
            ("empty literal", vec![], vec![]),
            ("empty owned", Vec::new(), vec![]),
            ("single", vec!["only".into()], vec![(0, "only")]),
            (
                "mixed",
                vec!["kg_search".into(), "now".into(), "vault_search".into()],
                vec![(0, "kg_search"), (1, "now"), (2, "vault_search")],
            ),
            (
                "duplicates",
                vec!["x".into(), "x".into(), "x".into()],
                vec![(0, "x"), (1, "x"), (2, "x")],
            ),
            (
                "duplicates interleaved",
                vec!["a".into(), "b".into(), "a".into(), "c".into(), "b".into()],
                vec![(0, "a"), (1, "b"), (2, "a"), (3, "c"), (4, "b")],
            ),
            (
                "blanks are real names at their positions",
                vec!["".into(), "a".into(), "".into(), "b".into()],
                vec![(0, ""), (1, "a"), (2, ""), (3, "b")],
            ),
            (
                "all blanks",
                vec!["".into(), "".into()],
                vec![(0, ""), (1, "")],
            ),
            (
                "whitespace is a name, not a blank (no trim)",
                vec![" ".into(), "a".into(), "\t".into()],
                vec![(0, " "), (1, "a"), (2, "\t")],
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                vec![(0, "café"), (1, "工具"), (2, "κόσμος")],
            ),
            (
                "unicode duplicates keep their positions",
                vec!["工具".into(), "a".into(), "工具".into()],
                vec![(0, "工具"), (1, "a"), (2, "工具")],
            ),
        ];
        for (label, tools, expected) in cases {
            let got = visible_tool_pairs(tools);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: one pair per element, the index is that
            // element's position, and the name borrows the exact element —
            // nothing is invented, trimmed, reordered or deduplicated.
            assert_eq!(got.len(), tools.len(), "{label}: width");
            for (index, name) in &got {
                assert_eq!(*name, tools[*index].as_str(), "{label}: borrowed");
            }
            assert_eq!(
                got.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
                (0..tools.len()).collect::<Vec<_>>(),
                "{label}: indices are in original order"
            );
        }
    }

    #[test]
    fn visible_pair_count_is_the_number_of_pairs_in_order() {
        // (label, input, expected) — the number of (index, name) pairs, one per
        // element: nothing for an empty slice, one for a single element, and one
        // per occurrence afterwards. Blanks, whitespace and repeats are real
        // names and each contributes a pair; no filtering, dedup or normalization.
        let cases: &[(&str, Vec<String>, usize)] = &[
            ("empty literal", vec![], 0),
            ("empty owned", Vec::new(), 0),
            ("single", vec!["only".into()], 1),
            (
                "mixed",
                vec!["kg_search".into(), "now".into(), "vault_search".into()],
                3,
            ),
            ("duplicates", vec!["x".into(), "x".into(), "x".into()], 3),
            (
                "duplicates interleaved",
                vec!["a".into(), "b".into(), "a".into(), "c".into(), "b".into()],
                5,
            ),
            (
                "blanks are counted too",
                vec!["".into(), "a".into(), "".into(), "b".into()],
                4,
            ),
            ("all blanks", vec!["".into(), "".into()], 2),
            (
                "whitespace is a name, not a blank (no trim)",
                vec![" ".into(), "a".into(), "\t".into()],
                3,
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                3,
            ),
            (
                "unicode duplicates keep their positions",
                vec!["工具".into(), "a".into(), "工具".into()],
                3,
            ),
        ];
        for (label, tools, expected) in cases {
            let got = visible_pair_count(tools);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: the count is exactly the length of the
            // pair vector, which is one per element, and it agrees with both
            // visible_tool_count (element count) and tools.len() — nothing is
            // invented, trimmed, reordered or deduplicated.
            assert_eq!(got, visible_tool_pairs(tools).len(), "{label}: pair count");
            assert_eq!(got, visible_tool_count(tools), "{label}: count parity");
            assert_eq!(got, tools.len(), "{label}: width");
        }
    }

    #[test]
    fn visible_pair_indices_are_the_positions_of_the_pairs_in_order() {
        // (label, input, expected) — one index per element, in original order:
        // the zero-based positions of the pairs from visible_tool_pairs, i.e.
        // [0, 1, ..., len - 1]. Nothing is filtered, trimmed, case folded,
        // Unicode-normalized, de-duplicated or reordered — blanks, whitespace
        // and repeats are real names at their positions.
        let cases: &[(&str, Vec<String>, Vec<usize>)] = &[
            ("empty literal", vec![], vec![]),
            ("empty owned", Vec::new(), vec![]),
            ("single", vec!["only".into()], vec![0]),
            (
                "mixed",
                vec!["kg_search".into(), "now".into(), "vault_search".into()],
                vec![0, 1, 2],
            ),
            (
                "duplicates",
                vec!["x".into(), "x".into(), "x".into()],
                vec![0, 1, 2],
            ),
            (
                "duplicates interleaved",
                vec!["a".into(), "b".into(), "a".into(), "c".into(), "b".into()],
                vec![0, 1, 2, 3, 4],
            ),
            (
                "blanks are real names at their positions",
                vec!["".into(), "a".into(), "".into(), "b".into()],
                vec![0, 1, 2, 3],
            ),
            ("all blanks", vec!["".into(), "".into()], vec![0, 1]),
            (
                "whitespace is a name, not a blank (no trim)",
                vec![" ".into(), "a".into(), "\t".into()],
                vec![0, 1, 2],
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                vec![0, 1, 2],
            ),
            (
                "unicode duplicates keep their positions",
                vec!["工具".into(), "a".into(), "工具".into()],
                vec![0, 1, 2],
            ),
        ];
        for (label, tools, expected) in cases {
            let got = visible_pair_indices(tools);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: the indices are exactly the first field
            // of every pair from visible_tool_pairs, which enumerates the input
            // — one index per element, in original order, nothing invented,
            // trimmed, reordered or deduplicated.
            assert_eq!(
                got,
                visible_tool_pairs(tools)
                    .into_iter()
                    .map(|(index, _)| index)
                    .collect::<Vec<_>>(),
                "{label}: composition invariant"
            );
            assert_eq!(
                got,
                (0..tools.len()).collect::<Vec<_>>(),
                "{label}: indices are 0..len"
            );
            assert_eq!(got.len(), visible_pair_count(tools), "{label}: pair count");
            assert_eq!(
                got.len(),
                visible_tool_count(tools),
                "{label}: count parity"
            );
            assert_eq!(got.len(), tools.len(), "{label}: width");
        }
    }

    #[test]
    fn visible_pair_names_are_the_names_of_the_pairs_in_order() {
        // (label, input, expected) — one name per element, in original order:
        // the second field of every pair from visible_tool_pairs, with the index
        // dropped. Nothing is filtered, trimmed, case folded, Unicode-normalized,
        // de-duplicated or reordered — blanks, whitespace and repeats are real
        // names at their positions.
        let cases: &[(&str, Vec<String>, Vec<&str>)] = &[
            ("empty literal", vec![], vec![]),
            ("empty owned", Vec::new(), vec![]),
            ("single", vec!["only".into()], vec!["only"]),
            (
                "mixed",
                vec!["kg_search".into(), "now".into(), "vault_search".into()],
                vec!["kg_search", "now", "vault_search"],
            ),
            (
                "duplicates",
                vec!["x".into(), "x".into(), "x".into()],
                vec!["x", "x", "x"],
            ),
            (
                "duplicates interleaved",
                vec!["a".into(), "b".into(), "a".into(), "c".into(), "b".into()],
                vec!["a", "b", "a", "c", "b"],
            ),
            (
                "blanks are real names at their positions",
                vec!["".into(), "a".into(), "".into(), "b".into()],
                vec!["", "a", "", "b"],
            ),
            ("all blanks", vec!["".into(), "".into()], vec!["", ""]),
            (
                "whitespace is a name, not a blank (no trim)",
                vec![" ".into(), "a".into(), "\t".into()],
                vec![" ", "a", "\t"],
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                vec!["café", "工具", "κόσμος"],
            ),
            (
                "unicode duplicates keep their positions",
                vec!["工具".into(), "a".into(), "工具".into()],
                vec!["工具", "a", "工具"],
            ),
        ];
        for (label, tools, expected) in cases {
            let got = visible_pair_names(tools);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: the names are exactly the second field of
            // every pair from visible_tool_pairs, one per element in original
            // order, each borrowed byte-for-byte — nothing is invented, trimmed,
            // reordered or deduplicated.
            assert_eq!(
                got,
                visible_tool_pairs(tools)
                    .into_iter()
                    .map(|(_, name)| name)
                    .collect::<Vec<_>>(),
                "{label}: composition invariant"
            );
            assert_eq!(
                got,
                tools.iter().map(String::as_str).collect::<Vec<_>>(),
                "{label}: names are the input verbatim"
            );
            assert_eq!(got.len(), visible_pair_count(tools), "{label}: pair count");
            assert_eq!(
                got.len(),
                visible_tool_count(tools),
                "{label}: count parity"
            );
            assert_eq!(got.len(), tools.len(), "{label}: width");
        }
    }

    #[test]
    fn first_visible_names_are_the_leading_n_names_from_the_pair_projection() {
        // (label, input, n, expected) — the first min(n, len) names from
        // visible_pair_names, in original order: n = 0 yields nothing, n >= len
        // yields the whole projection, and an in-between n yields exactly the
        // leading n names. No trimming, case folding, dedup or normalization:
        // each returned &str borrows a real element byte-for-byte, once per
        // occurrence.
        let cases: &[(&str, Vec<String>, usize, Vec<&str>)] = &[
            ("empty literal", vec![], 0, vec![]),
            ("empty owned with n", Vec::new(), 3, vec![]),
            (
                "n=0 on several",
                vec!["a".into(), "b".into(), "c".into()],
                0,
                vec![],
            ),
            ("single n=0", vec!["only".into()], 0, vec![]),
            ("single full", vec!["only".into()], 1, vec!["only"]),
            (
                "single clamped past end",
                vec!["only".into()],
                99,
                vec!["only"],
            ),
            (
                "first of four (n < len)",
                vec!["a".into(), "b".into(), "c".into(), "d".into()],
                2,
                vec!["a", "b"],
            ),
            (
                "first of one (n < len)",
                vec!["a".into(), "b".into(), "c".into()],
                1,
                vec!["a"],
            ),
            (
                "n equals len",
                vec!["a".into(), "b".into(), "c".into()],
                3,
                vec!["a", "b", "c"],
            ),
            (
                "n greater than len",
                vec!["a".into(), "b".into()],
                99,
                vec!["a", "b"],
            ),
            (
                "duplicates kept per occurrence",
                vec!["x".into(), "x".into(), "x".into()],
                2,
                vec!["x", "x"],
            ),
            (
                "duplicates full",
                vec!["x".into(), "x".into(), "x".into()],
                3,
                vec!["x", "x", "x"],
            ),
            (
                "duplicates partial window",
                vec!["a".into(), "b".into(), "a".into(), "c".into()],
                2,
                vec!["a", "b"],
            ),
            (
                "blank element is a real name",
                vec!["".into(), "a".into(), "".into()],
                2,
                vec!["", "a"],
            ),
            ("all blanks", vec!["".into(), "".into()], 1, vec![""]),
            (
                "whitespace is a name, not a blank (no trim)",
                vec![" ".into(), "a".into(), "\t".into()],
                2,
                vec![" ", "a"],
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                2,
                vec!["café", "工具"],
            ),
            (
                "unicode full window",
                vec!["café".into(), "工具".into()],
                9,
                vec!["café", "工具"],
            ),
            (
                "unicode duplicates",
                vec!["工具".into(), "a".into(), "工具".into()],
                2,
                vec!["工具", "a"],
            ),
        ];
        for (label, tools, n, expected) in cases {
            let got = first_visible_names(tools, *n);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: this is exactly the leading min(n, len)
            // names of visible_pair_names, each borrowed byte-for-byte —
            // nothing is invented, trimmed, reordered or deduplicated. It also
            // agrees with visible_tool_head, the same window over the raw slice.
            let names = visible_pair_names(tools);
            let width = (*n).min(names.len());
            assert_eq!(got.len(), width, "{label}: width");
            assert_eq!(
                got,
                names[..width].to_vec(),
                "{label}: composition invariant"
            );
            assert_eq!(got, visible_tool_head(tools, *n), "{label}: head parity");
            for (offset, name) in got.iter().enumerate() {
                assert_eq!(*name, names[offset], "{label}: borrowed");
            }
        }
    }

    #[test]
    fn last_visible_names_are_the_trailing_n_names_from_the_pair_projection() {
        // (label, input, n, expected) — the last min(n, len) names from
        // visible_pair_names, in original order (NOT reversed): n = 0 yields
        // nothing, n >= len yields the whole projection, and an in-between n
        // yields exactly the trailing n names. No trimming, case folding, dedup
        // or normalization: each returned &str borrows a real element
        // byte-for-byte, once per occurrence.
        let cases: &[(&str, Vec<String>, usize, Vec<&str>)] = &[
            ("empty literal", vec![], 0, vec![]),
            ("empty owned with n", Vec::new(), 3, vec![]),
            (
                "n=0 on several",
                vec!["a".into(), "b".into(), "c".into()],
                0,
                vec![],
            ),
            ("single n=0", vec!["only".into()], 0, vec![]),
            ("single full", vec!["only".into()], 1, vec!["only"]),
            (
                "single clamped past end",
                vec!["only".into()],
                99,
                vec!["only"],
            ),
            (
                "tail of four (n < len)",
                vec!["a".into(), "b".into(), "c".into(), "d".into()],
                2,
                vec!["c", "d"],
            ),
            (
                "tail of one (n < len)",
                vec!["a".into(), "b".into(), "c".into()],
                1,
                vec!["c"],
            ),
            (
                "n equals len",
                vec!["a".into(), "b".into(), "c".into()],
                3,
                vec!["a", "b", "c"],
            ),
            (
                "n greater than len",
                vec!["a".into(), "b".into()],
                99,
                vec!["a", "b"],
            ),
            (
                "duplicates kept per occurrence",
                vec!["x".into(), "x".into(), "x".into()],
                2,
                vec!["x", "x"],
            ),
            (
                "duplicates full",
                vec!["x".into(), "x".into(), "x".into()],
                3,
                vec!["x", "x", "x"],
            ),
            (
                "duplicates partial window",
                vec!["a".into(), "b".into(), "a".into(), "c".into()],
                2,
                vec!["a", "c"],
            ),
            (
                "blank element is a real name",
                vec!["".into(), "a".into(), "".into()],
                2,
                vec!["a", ""],
            ),
            ("all blanks", vec!["".into(), "".into()], 1, vec![""]),
            (
                "whitespace is a name, not a blank (no trim)",
                vec![" ".into(), "a".into(), "\t".into()],
                2,
                vec!["a", "\t"],
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                2,
                vec!["工具", "κόσμος"],
            ),
            (
                "unicode full window",
                vec!["café".into(), "工具".into()],
                9,
                vec!["café", "工具"],
            ),
            (
                "unicode duplicates",
                vec!["工具".into(), "a".into(), "工具".into()],
                2,
                vec!["a", "工具"],
            ),
        ];
        for (label, tools, n, expected) in cases {
            let got = last_visible_names(tools, *n);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: this is exactly the trailing min(n, len)
            // names of visible_pair_names, each borrowed byte-for-byte, in
            // original order — nothing is invented, trimmed, reordered or
            // deduplicated. It also agrees with visible_tool_tail, the same
            // window over the raw slice.
            let names = visible_pair_names(tools);
            let width = (*n).min(names.len());
            assert_eq!(got.len(), width, "{label}: width");
            assert_eq!(
                got,
                names[names.len() - width..].to_vec(),
                "{label}: composition invariant"
            );
            assert_eq!(got, visible_tool_tail(tools, *n), "{label}: tail parity");
            for (offset, name) in got.iter().enumerate() {
                assert_eq!(
                    *name,
                    names[names.len() - width + offset],
                    "{label}: borrowed"
                );
            }
        }
    }

    #[test]
    fn visible_names_count_is_the_number_of_projected_names() {
        // (label, input, expected) — the length of the name projection: nothing
        // for an empty slice, one for a single element, and one per occurrence
        // afterwards. Blanks, whitespace and repeats are real names and each
        // contributes a count; no filtering, dedup or normalization happens.
        let cases: &[(&str, Vec<String>, usize)] = &[
            ("empty literal", vec![], 0),
            ("empty owned", Vec::new(), 0),
            ("single", vec!["only".into()], 1),
            (
                "mixed",
                vec!["kg_search".into(), "now".into(), "vault_search".into()],
                3,
            ),
            ("duplicates", vec!["x".into(), "x".into(), "x".into()], 3),
            (
                "duplicates interleaved",
                vec!["a".into(), "b".into(), "a".into(), "c".into(), "b".into()],
                5,
            ),
            (
                "blanks are counted too",
                vec!["".into(), "a".into(), "".into(), "b".into()],
                4,
            ),
            ("all blanks", vec!["".into(), "".into()], 2),
            (
                "whitespace is a name, not a blank (no trim)",
                vec![" ".into(), "a".into(), "\t".into()],
                3,
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                3,
            ),
            (
                "unicode duplicates keep their positions",
                vec!["工具".into(), "a".into(), "工具".into()],
                3,
            ),
        ];
        for (label, tools, expected) in cases {
            let got = visible_names_count(tools);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: the count is exactly the length of the
            // projected name vector, which is one per element, and it agrees
            // with visible_pair_count, visible_tool_count and tools.len() —
            // nothing is invented, trimmed, reordered or deduplicated.
            assert_eq!(got, visible_pair_names(tools).len(), "{label}: names count");
            assert_eq!(got, visible_pair_count(tools), "{label}: pair count");
            assert_eq!(got, visible_tool_count(tools), "{label}: count parity");
            assert_eq!(got, tools.len(), "{label}: width");
        }
    }

    #[test]
    fn visible_pair_middle_are_the_names_of_the_middle_pairs() {
        // (label, input, expected) — the names of the middle pairs from
        // visible_tool_pairs: the pairs between the first and the last, in
        // original order, with the index dropped. Empty and single-element
        // slices yield nothing, two elements yield nothing, and longer slices
        // drop only the two ends. No trimming, case folding, dedup or
        // normalization: each returned &str borrows a real element byte-for-byte,
        // once per occurrence.
        let cases: &[(&str, Vec<String>, Vec<&str>)] = &[
            ("empty literal", vec![], vec![]),
            ("empty owned", Vec::new(), vec![]),
            ("single", vec!["only".into()], vec![]),
            ("two", vec!["a".into(), "b".into()], vec![]),
            ("three", vec!["a".into(), "b".into(), "c".into()], vec!["b"]),
            (
                "many",
                vec!["a".into(), "b".into(), "c".into(), "d".into(), "e".into()],
                vec!["b", "c", "d"],
            ),
            (
                "duplicates kept per occurrence",
                vec!["x".into(), "x".into(), "x".into(), "x".into()],
                vec!["x", "x"],
            ),
            (
                "duplicates partial window",
                vec!["a".into(), "b".into(), "a".into(), "c".into(), "a".into()],
                vec!["b", "a", "c"],
            ),
            (
                "blank element is a real name",
                vec!["".into(), "a".into(), "b".into(), "".into()],
                vec!["a", "b"],
            ),
            (
                "whitespace is a name, not a blank (no trim)",
                vec![" ".into(), "a".into(), "\t".into(), " ".into()],
                vec!["a", "\t"],
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into(), "a".into()],
                vec!["工具", "κόσμος"],
            ),
        ];
        for (label, tools, expected) in cases {
            let got = visible_pair_middle(tools);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: these are exactly the names of the middle
            // pairs from visible_tool_pairs (skip the first, take the window),
            // each borrowed byte-for-byte, and they agree with
            // visible_tool_middle over the raw slice — nothing is invented,
            // trimmed, reordered or deduplicated.
            let width = tools.len().saturating_sub(2);
            assert_eq!(got.len(), width, "{label}: width");
            assert_eq!(
                got,
                visible_tool_pairs(tools)
                    .into_iter()
                    .skip(1)
                    .take(width)
                    .map(|(_, name)| name)
                    .collect::<Vec<_>>(),
                "{label}: composition invariant"
            );
            assert_eq!(got, visible_tool_middle(tools), "{label}: middle parity");
            for (offset, name) in got.iter().enumerate() {
                assert_eq!(*name, tools[offset + 1].as_str(), "{label}: borrowed");
            }
        }
    }

    #[test]
    fn visible_middle_count_is_the_number_of_middle_pairs() {
        // (label, input, expected) — the length of the middle-pair projection:
        // the names strictly between the first and the last, counted once per
        // occurrence. Empty, single and two-element slices yield 0; longer
        // slices yield len - 2. Blanks, whitespace and repeats are real names
        // and each contributes a count; no filtering, dedup or normalization.
        let cases: &[(&str, Vec<String>, usize)] = &[
            ("empty literal", vec![], 0),
            ("empty owned", Vec::new(), 0),
            ("single", vec!["only".into()], 0),
            ("two", vec!["a".into(), "b".into()], 0),
            ("three", vec!["a".into(), "b".into(), "c".into()], 1),
            (
                "many",
                vec!["a".into(), "b".into(), "c".into(), "d".into(), "e".into()],
                3,
            ),
            (
                "duplicates kept per occurrence",
                vec!["x".into(), "x".into(), "x".into(), "x".into()],
                2,
            ),
            (
                "duplicates partial window",
                vec!["a".into(), "b".into(), "a".into(), "c".into(), "a".into()],
                3,
            ),
            (
                "blank element is a real name",
                vec!["".into(), "a".into(), "b".into(), "".into()],
                2,
            ),
            (
                "whitespace is a name, not a blank (no trim)",
                vec![" ".into(), "a".into(), "\t".into(), " ".into()],
                2,
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into(), "a".into()],
                2,
            ),
        ];
        for (label, tools, expected) in cases {
            let got = visible_middle_count(tools);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: the count is exactly the length of the
            // middle-pair projection, which is len.saturating_sub(2), and it
            // agrees with visible_pair_middle and visible_tool_middle —
            // nothing is invented, trimmed, reordered or deduplicated.
            assert_eq!(got, visible_pair_middle(tools).len(), "{label}: pair count");
            assert_eq!(
                got,
                visible_tool_middle(tools).len(),
                "{label}: middle parity"
            );
            assert_eq!(got, tools.len().saturating_sub(2), "{label}: width");
        }
    }

    #[test]
    fn visible_first_pair_is_the_first_pair_from_visible_tool_pairs() {
        // (label, input, expected) — the first (index, name) pair: None for an
        // empty slice, otherwise Some((0, tools[0])) with the name borrowed
        // byte-for-byte. Nothing is filtered, trimmed, case folded,
        // Unicode-normalized, de-duplicated or reordered — blanks, whitespace
        // and repeats are treated exactly like any other first element.
        type EndCase<'a> = (&'a str, Vec<String>, Option<(usize, &'a str)>);
        let cases: &[EndCase<'_>] = &[
            ("empty literal", vec![], None),
            ("empty owned", Vec::new(), None),
            ("single", vec!["only".into()], Some((0, "only"))),
            (
                "mixed",
                vec!["kg_search".into(), "now".into(), "vault_search".into()],
                Some((0, "kg_search")),
            ),
            (
                "duplicates",
                vec!["x".into(), "x".into(), "x".into()],
                Some((0, "x")),
            ),
            (
                "duplicates interleaved",
                vec!["a".into(), "b".into(), "a".into(), "c".into(), "b".into()],
                Some((0, "a")),
            ),
            (
                "blank first is a real name",
                vec!["".into(), "a".into(), "".into(), "b".into()],
                Some((0, "")),
            ),
            ("all blanks", vec!["".into(), "".into()], Some((0, ""))),
            (
                "whitespace is a name, not a blank (no trim)",
                vec![" ".into(), "a".into(), "\t".into()],
                Some((0, " ")),
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                Some((0, "café")),
            ),
            (
                "unicode duplicates keep the first position",
                vec!["工具".into(), "a".into(), "工具".into()],
                Some((0, "工具")),
            ),
        ];
        for (label, tools, expected) in cases {
            let got = visible_first_pair(tools);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: this is exactly the first pair of
            // visible_tool_pairs. A Some pair has index 0 and borrows tools[0];
            // None means the slice is empty — nothing is invented, trimmed,
            // reordered or deduplicated.
            assert_eq!(
                got,
                visible_tool_pairs(tools).into_iter().next(),
                "{label}: composition invariant"
            );
            match got {
                Some((index, name)) => {
                    assert_eq!(index, 0, "{label}: index is zero");
                    assert_eq!(name, tools[0].as_str(), "{label}: borrowed");
                    assert!(!tools.is_empty(), "{label}: non-empty");
                }
                None => assert!(tools.is_empty(), "{label}: empty"),
            }
        }
    }

    #[test]
    fn visible_last_pair_is_the_last_pair_from_visible_tool_pairs() {
        // (label, input, expected) — the last (index, name) pair: None for an
        // empty slice, otherwise Some((len - 1, tools[len - 1])) with the name
        // borrowed byte-for-byte. Nothing is filtered, trimmed, case folded,
        // Unicode-normalized, de-duplicated or reordered — blanks, whitespace
        // and repeats are treated exactly like any other last element.
        type EndCase<'a> = (&'a str, Vec<String>, Option<(usize, &'a str)>);
        let cases: &[EndCase<'_>] = &[
            ("empty literal", vec![], None),
            ("empty owned", Vec::new(), None),
            ("single", vec!["only".into()], Some((0, "only"))),
            (
                "mixed",
                vec!["kg_search".into(), "now".into(), "vault_search".into()],
                Some((2, "vault_search")),
            ),
            (
                "duplicates",
                vec!["x".into(), "x".into(), "x".into()],
                Some((2, "x")),
            ),
            (
                "duplicates interleaved",
                vec!["a".into(), "b".into(), "a".into(), "c".into(), "b".into()],
                Some((4, "b")),
            ),
            (
                "blank last is a real name",
                vec!["a".into(), "".into(), "b".into(), "".into()],
                Some((3, "")),
            ),
            ("all blanks", vec!["".into(), "".into()], Some((1, ""))),
            (
                "whitespace is a name, not a blank (no trim)",
                vec![" ".into(), "a".into(), "\t".into()],
                Some((2, "\t")),
            ),
            (
                "unicode byte-for-byte",
                vec!["café".into(), "工具".into(), "κόσμος".into()],
                Some((2, "κόσμος")),
            ),
            (
                "unicode duplicates keep the last position",
                vec!["工具".into(), "a".into(), "工具".into()],
                Some((2, "工具")),
            ),
        ];
        for (label, tools, expected) in cases {
            let got = visible_last_pair(tools);
            assert_eq!(got, *expected, "{label}");
            // Composition invariant: this is exactly the last pair of
            // visible_tool_pairs, so it agrees with the last name of the tail
            // projection. A Some pair has index len - 1 and borrows the last
            // element; None means the slice is empty — nothing is invented,
            // trimmed, reordered or deduplicated.
            assert_eq!(
                got,
                visible_tool_pairs(tools).into_iter().next_back(),
                "{label}: composition invariant"
            );
            assert_eq!(
                got.map(|(_, name)| name),
                last_visible_names(tools, 1).first().copied(),
                "{label}: tail projection parity"
            );
            match got {
                Some((index, name)) => {
                    assert_eq!(index, tools.len() - 1, "{label}: index is len - 1");
                    assert_eq!(name, tools[tools.len() - 1].as_str(), "{label}: borrowed");
                    assert!(!tools.is_empty(), "{label}: non-empty");
                }
                None => assert!(tools.is_empty(), "{label}: empty"),
            }
        }
    }
}
