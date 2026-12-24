//! `mn open` — open deep-links to the memnoth cloud console.
//!
//! [`render_open_target`] is the pure, one-line summary of that resolution: it
//! reads only the request fields, never the console origin or a browser, and a
//! blank page means no target. The URL builder and the summary share one alias
//! table, so the two cannot disagree about which console route a page means.

use anyhow::{Context, Result};
use std::process::Command;

use crate::context::AppContext;
use crate::output::{ErrorOutcome, Outcome};

/// Run `mn open`.
pub fn run(ctx: &AppContext, args: &crate::cli::OpenArgs) -> Result<Outcome, ErrorOutcome> {
    let url = build_console_url(args, ctx)?;

    if args.json {
        let data = serde_json::json!({
            "url": url,
            "page": args.page,
            "project_id": args.project_id,
            "session_id": args.session_id,
        });
        return Ok(Outcome::new("open", url.clone(), data));
    }

    if args.no_browser {
        // Not printed here: the outcome's message *is* the URL, and every verb's
        // renderer prints that once. Printing it here put it on screen twice.
        return Ok(Outcome::new(
            "open",
            url,
            serde_json::json!({ "opened": false }),
        ));
    }

    open_browser(&url).context("Failed to open browser")?;

    Ok(Outcome::new(
        "open",
        format!("Opened {}", url),
        serde_json::json!({ "opened": true, "url": url }),
    ))
}

/// Resolve a lowercased page to the console route it actually serves.
///
/// The alias table lives here so [`build_console_url`] and
/// [`render_open_target`] cannot drift: both name the same real routes, and a
/// page the table does not know is still a console route, never an origin path.
fn resolve_console_route(page: &str, project_id: Option<&str>) -> String {
    match page {
        "dashboard" | "dash" => "dashboard".to_string(),
        "projects" | "project" => match project_id {
            Some(id) => format!("projects/{id}"),
            None => "projects".to_string(),
        },
        // The console has no per-session route: a session is a row in a list,
        // and its drawer is opened by `?session=`. A path segment here 404s.
        "sessions" | "session" => "sessions".to_string(),
        "settings" | "config" => "settings".to_string(),
        "usage" | "costs" | "billing" => "usage".to_string(),
        "org" | "organization" => "org".to_string(),
        "teams" | "team" => "teams".to_string(),
        "api-keys" | "apikeys" | "keys" => "api-keys".to_string(),
        "workspaces" | "workspace" => "workspaces".to_string(),
        "connectors" | "integrations" => "connectors".to_string(),
        "sharing" | "share" => "sharing".to_string(),
        _ => page.to_string(),
    }
}

/// One-line, environment-free summary of the console page `mn open` targets.
///
/// Reads only the request fields: no console origin, no clock, no browser.
/// The page alias is resolved by [`resolve_console_route`], the same table the
/// URL builder uses, so the summary cannot name a route the URL does not. A
/// project id is a path segment on `projects`; a session id is shown only on
/// the pages that read it, where the URL carries it as a query value. A blank
/// page (empty or whitespace only) has no target and renders as `none`.
pub fn render_open_target(args: &crate::cli::OpenArgs) -> String {
    let page = args.page.to_lowercase();
    if page.trim().is_empty() {
        return "none".to_string();
    }
    let route = resolve_console_route(&page, args.project_id.as_deref());
    match (page.starts_with("session"), args.session_id.as_deref()) {
        (true, Some(id)) => format!("page={route} session={id}"),
        _ => format!("page={route}"),
    }
}

/// Build the console URL based on page and parameters.
///
/// The mount lives in [`crate::context::console_url`]; this function only decides
/// which console route a verb means.
fn build_console_url(args: &crate::cli::OpenArgs, _ctx: &AppContext) -> Result<String> {
    let page = args.page.to_lowercase();
    // Decided before the resolve: a session id is a query value, not a path
    // segment, and `starts_with` keeps aliases like `sessions` covered.
    let is_sessions = page.starts_with("session");
    let route = resolve_console_route(&page, args.project_id.as_deref());
    let mut url = crate::context::console_url(&route);

    // The session a reader asked for, as the drawer the console actually has.
    //
    // No `?workspace=`: every link used to carry one, and no console route reads
    // it — the sessions page validates `day`, `session` and `project` and drops
    // anything else. A parameter nothing consumes is a promise to the reader that
    // the page is filtered by this directory, which it is not.
    let query = if is_sessions && let Some(id) = args.session_id.as_deref() {
        format!("?session={}", encode_query_component(id))
    } else {
        String::new()
    };
    url.push_str(&query);

    Ok(url)
}

/// Percent-encode one query-string value (RFC 3986 unreserved set kept literal).
///
/// A session id comes from a file name, so it can hold a space or an `&`. The
/// console would read either as a different id, so the value is encoded here
/// rather than trusted.
fn encode_query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Open a URL in the default browser.
fn open_browser(url: &str) -> Result<()> {
    // One statement per platform and a single `Ok(())` at the end. A `return`
    // inside whichever block is last on this host is needless there, and only
    // a clippy run on that host says so.
    #[cfg(target_os = "macos")]
    Command::new("open").arg(url).spawn()?;

    #[cfg(target_os = "windows")]
    Command::new("cmd").args(["/c", "start", "", url]).spawn()?;

    #[cfg(target_os = "linux")]
    Command::new("xdg-open").arg(url).spawn()?;

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        anyhow::bail!("Unsupported platform for opening browser");
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(page: &str) -> crate::cli::OpenArgs {
        crate::cli::OpenArgs {
            page: page.to_string(),
            project_id: None,
            session_id: None,
            no_browser: true,
            json: false,
        }
    }

    fn with_project(mut request: crate::cli::OpenArgs, id: &str) -> crate::cli::OpenArgs {
        request.project_id = Some(id.to_string());
        request
    }

    fn with_session(mut request: crate::cli::OpenArgs, id: &str) -> crate::cli::OpenArgs {
        request.session_id = Some(id.to_string());
        request
    }

    #[test]
    fn render_open_target_resolves_every_console_alias_exactly() {
        // One row per string the resolver actually accepts, including the
        // catch-all: an unknown page is still a console route, not a no-target.
        let cases = [
            ("dashboard", "page=dashboard"),
            ("dash", "page=dashboard"),
            ("projects", "page=projects"),
            ("project", "page=projects"),
            ("sessions", "page=sessions"),
            ("session", "page=sessions"),
            ("settings", "page=settings"),
            ("config", "page=settings"),
            ("usage", "page=usage"),
            ("costs", "page=usage"),
            ("billing", "page=usage"),
            ("org", "page=org"),
            ("organization", "page=org"),
            ("teams", "page=teams"),
            ("team", "page=teams"),
            ("api-keys", "page=api-keys"),
            ("apikeys", "page=api-keys"),
            ("keys", "page=api-keys"),
            ("workspaces", "page=workspaces"),
            ("workspace", "page=workspaces"),
            ("connectors", "page=connectors"),
            ("integrations", "page=connectors"),
            ("sharing", "page=sharing"),
            ("share", "page=sharing"),
            ("audit-log", "page=audit-log"),
            // Case folds like the URL builder; unicode is kept verbatim after
            // folding, not escaped or dropped.
            ("CAFÉ", "page=café"),
            ("café", "page=café"),
        ];
        for (page, expected) in cases {
            assert_eq!(render_open_target(&request(page)), expected, "{page}");
        }
    }

    #[test]
    fn render_open_target_shows_only_the_id_that_narrows_the_page() {
        // A project id is a path segment; a session id is a query value and is
        // shown only on pages that start with `session`, as the URL builder does.
        let cases = [
            (with_project(request("projects"), "42"), "page=projects/42"),
            (with_project(request("project"), "p-1"), "page=projects/p-1"),
            (
                with_session(request("sessions"), "abc"),
                "page=sessions session=abc",
            ),
            (
                with_session(request("session"), "s-1"),
                "page=sessions session=s-1",
            ),
            (with_session(request("dashboard"), "abc"), "page=dashboard"),
            (with_project(request("settings"), "42"), "page=settings"),
        ];
        for (given, expected) in cases {
            assert_eq!(render_open_target(&given), expected);
        }
    }

    #[test]
    fn render_open_target_of_a_blank_page_is_none() {
        // An id cannot give a blank page a target.
        for page in ["", " ", "\t"] {
            assert_eq!(render_open_target(&request(page)), "none", "{page:?}");
            assert_eq!(
                render_open_target(&with_session(request(page), "abc")),
                "none",
                "{page:?} with session id"
            );
        }
    }

    #[test]
    fn render_open_target_depends_on_no_flags_and_is_repeatable() {
        // Pure: display flags are not part of the target, and the same request
        // renders the same line twice.
        let plain = request("usage");
        let mut flagged = request("usage");
        flagged.no_browser = true;
        flagged.json = true;
        assert_eq!(render_open_target(&flagged), render_open_target(&plain));
        assert_eq!(render_open_target(&plain), "page=usage");
    }
}
