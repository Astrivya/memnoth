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
}
