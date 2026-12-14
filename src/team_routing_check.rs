//! Wave-6 P0-09 honest team-routing checker — a checker, not a routing fix.
//!
//! Current hosted team routing is org-keyed: the tenant key is
//! `org:<slug>+team` and carries no team id, so every team in the org
//! shares one key and team-vs-team isolation (gate G8) is not achievable
//! on it. [`check`] inspects a tenant key and reports that honestly: an
//! org-keyed key always yields `g8_achievable: false` with reason
//! `org-keyed-routing-no-team-id` naming the key. It never claims
//! isolation for an org-keyed input.
//!
//! Only a key that embeds a specific team id (the documented form is
//! `org:<slug>+team:<id>`) makes G8 achievable, and then only for that
//! one team: every other team in `teams` is reported as not isolated by
//! the key. This module changes no routing; it only grades the key it
//! is handed.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-team-routing-check/1";

/// Reason code for an org-keyed key that embeds no team id.
pub const REASON_ORG_KEYED_NO_TEAM_ID: &str = "org-keyed-routing-no-team-id";

/// Extract the specific team id embedded in `key`, if any.
///
/// Recognised segment forms are `+team:<id>`, `+team/<id>`, `+team-<id>`
/// and the bare `team` segment forms `:team:<id>` / `:team/<id>`. The id
/// runs to the next `+`, `:` or `/` segment separator. A bare trailing
/// `+team` (or `+team:` with nothing after it) embeds no id and yields
/// `None`.
fn embedded_team_id(key: &str) -> Option<String> {
    let segment = |rest: &str| -> Option<String> {
        let id = rest
            .split(|c| c == '+' || c == ':' || c == '/')
            .next()
            .unwrap_or_default()
            .trim();
        if id.is_empty() {
            None
        } else {
            Some(id.to_string())
        }
    };
    if let Some((_, rest)) = key.split_once("+team") {
        if let Some(id) = rest
            .strip_prefix(':')
            .or_else(|| rest.strip_prefix('/'))
            .or_else(|| rest.strip_prefix('-'))
        {
            if let Some(id) = segment(id) {
                return Some(id);
            }
        }
    }
    for marker in [":team:", ":team/"] {
        if let Some((_, rest)) = key.rsplit_once(marker) {
            if let Some(id) = segment(rest) {
                return Some(id);
            }
        }
    }
    None
}

/// Whether `key` carries a bare team segment with no team id after it,
/// as in `org:<slug>+team` or `org:<slug>+team:`.
fn has_bare_team_segment(key: &str) -> bool {
    if key.ends_with("+team") {
        return true;
    }
    match key.split_once("+team") {
        Some((_, rest)) => matches!(rest, ":" | "/" | "-"),
        None => false,
    }
}

/// Grade one tenant key for team-vs-team isolation (gate G8).
///
/// * Empty key: refused — `g8_achievable` is false, reason
///   `empty-tenant-key`. [`run`] additionally returns an error for it.
/// * Org-keyed key (ends in `+team`, no team id segment): honest false —
///   `g8_achievable` is false, `org_keyed` is true, both ids are null /
///   empty, and reason is `org-keyed-routing-no-team-id` with the key
///   named in `detail`. No team is reported isolated.
/// * Key embedding a specific team id: `g8_achievable` is true for that
///   team only — `isolated_teams` holds exactly that id and every other
///   entry of `teams` is listed in `non_isolated_teams`.
/// * Any other key with no embedded team id: false, reason
///   `no-embedded-team-id`. Isolation is never claimed without an id.
pub fn check(tenant_key: &str, teams: &[String]) -> Value {
    let key = tenant_key.trim();
    if key.is_empty() {
        return json!({
            "schema": SCHEMA,
            "tenant_key": key,
            "teams": teams,
            "org_keyed": false,
            "embedded_team_id": Value::Null,
            "team_id": Value::Null,
            "g8_achievable": false,
            "isolated_teams": [],
            "non_isolated_teams": teams,
            "reason": "empty-tenant-key",
            "detail": "tenant key is empty; an empty key routes nowhere, so G8 team-vs-team isolation is not achievable and the key is refused",
        });
    }

    if let Some(team_id) = embedded_team_id(key) {
        let non_isolated: Vec<&String> = teams.iter().filter(|team| *team != &team_id).collect();
        return json!({
            "schema": SCHEMA,
            "tenant_key": key,
            "teams": teams,
            "org_keyed": false,
            "embedded_team_id": team_id,
            "team_id": team_id,
            "g8_achievable": true,
            "isolated_teams": [team_id],
            "non_isolated_teams": non_isolated,
            "reason": "team-id-embedded",
            "detail": format!(
                "tenant key '{key}' embeds team id '{team_id}', so G8 team-vs-team isolation is achievable for that team only; the other listed teams are not isolated by this key"
            ),
        });
    }

    if has_bare_team_segment(key) {
        return json!({
            "schema": SCHEMA,
            "tenant_key": key,
            "teams": teams,
            "org_keyed": true,
            "embedded_team_id": Value::Null,
            "team_id": Value::Null,
            "g8_achievable": false,
            "isolated_teams": [],
            "non_isolated_teams": teams,
            "reason": REASON_ORG_KEYED_NO_TEAM_ID,
            "detail": format!(
                "tenant key '{key}' is org-keyed routing with no team id segment, so G8 team-vs-team isolation is not achievable on this key; every team in the org shares it"
            ),
        });
    }

    json!({
        "schema": SCHEMA,
        "tenant_key": key,
        "teams": teams,
        "org_keyed": false,
        "embedded_team_id": Value::Null,
        "team_id": Value::Null,
        "g8_achievable": false,
        "isolated_teams": [],
        "non_isolated_teams": teams,
        "reason": "no-embedded-team-id",
        "detail": format!(
            "tenant key '{key}' embeds no specific team id, so G8 team-vs-team isolation is not achievable on this key"
        ),
    })
}

/// CLI-shaped entry point: read `tenant_key` and the optional `teams`
/// array of strings from a JSON object and return the [`check`] receipt.
///
/// An empty or whitespace-only `tenant_key` is refused with an error
/// (the core [`check`] still returns an honest false receipt for it);
/// a missing or non-string `tenant_key`, or a `teams` value that is not
/// an array of strings, is likewise an error.
pub fn run(args: &Value) -> Result<Value> {
    let tenant_key = args
        .get("tenant_key")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'tenant_key' string"))?;
    if tenant_key.trim().is_empty() {
        bail!("'tenant_key' must not be empty");
    }
    let mut teams = Vec::new();
    if let Some(value) = args.get("teams") {
        for team in value
            .as_array()
            .ok_or_else(|| anyhow!("'teams' must be an array of strings"))?
        {
            teams.push(
                team.as_str()
                    .ok_or_else(|| anyhow!("'teams' must be an array of strings"))?
                    .to_string(),
            );
        }
    }
    Ok(check(tenant_key, &teams))
}
