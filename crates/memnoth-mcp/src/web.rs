//! Opt-in web research: discovery (`web_search`) and reading one page
//! (`web_fetch`).
//!
//! This is the one tool family that is read-only in *capability* terms but is
//! still network egress. It is therefore off unless `MEMNOTH_WEB_RESEARCH=1`,
//! and it is never in the `memory` profile: a local read-only coding agent must
//! not silently browse. The gate lives in `advertised_tools` (tools/list) and
//! in `tools_call` (tools/call); both are in `lib.rs`, so the opt-in cannot be
//! bypassed by calling the name directly.
//!
//! `net_guard` lives in the root `memnoth` binary crate, which depends on this
//! crate, so it cannot be imported here without a cycle. [`validate_url`]
//! mirrors its literal checks and adds request-time DNS refusal locally. This
//! is a *strict* check: https only, no embedded credentials, no loopback,
//! private, link-local, metadata, multicast or documentation addresses. A
//! hostname that resolves into one of those ranges is refused before any
//! request is sent. Redirects are followed by hand, and every hop goes
//! through the same DNS-resolving validation before its socket opens. What
//! remains outside any pre-request check is a host that rebinds between
//! validation and connect within a single hop.

use std::future::Future;
use std::net::{IpAddr, ToSocketAddrs};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::{Client, Url, redirect::Policy};
use serde_json::{Value, json};

/// Default number of search results when the caller does not ask for one.
const DEFAULT_RESULTS: usize = 5;
/// Hard ceiling on search results, whatever the caller asks for.
const MAX_RESULTS: usize = 10;
/// Response body ceiling for a search (DDG HTML is verbose, Exa is JSON).
const MAX_SEARCH_BYTES: usize = 512 * 1024;
/// Response body ceiling for a fetched page.
const MAX_FETCH_BYTES: usize = 512 * 1024;
/// Characters of page text returned to the host.
const MAX_FETCH_CHARS: usize = 24_000;
/// Per-field ceilings on shaped results.
const TITLE_CHARS: usize = 200;
const SNIPPET_CHARS: usize = 400;
const URL_CHARS: usize = 2048;
/// Under the 15s ceiling: one search or fetch must never hold a tool call hostage.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(12);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

const EXA_URL: &str = "https://api.exa.ai/search";
const DDG_URL: &str = "https://html.duckduckgo.com/html/";
const JINA_PREFIX: &str = "https://r.jina.ai/";
const USER_AGENT: &str = "memnoth-web-research/1";

/// Whether web research is opted into for this process.
pub(crate) fn enabled() -> bool {
    matches!(
        std::env::var("MEMNOTH_WEB_RESEARCH").as_deref(),
        Ok("1") | Ok("true") | Ok("yes") | Ok("on")
    )
}

/// Whether the caller is one of this module's two tools.
pub(crate) fn is_web_tool(name: &str) -> bool {
    matches!(name, "web_search" | "web_fetch")
}

/// The tool definitions a profile may see, with the opt-in applied.
///
/// `visible_tools` stays the definition projection so the parity tests can
/// cross-check it against `TOOL_PROFILES`. This is the *exposure* projection:
/// the same set with egress removed unless the operator opted in. Used by
/// `tools/list`, `doctor` and the counts pseudo-tool in `lib.rs`. A read-only
/// launch also drops the tools it would refuse (see `read_only_surface`).
pub(crate) fn advertised_tools(profile: crate::Profile) -> Vec<Value> {
    let mut tools = crate::visible_tools(profile);
    if !enabled() {
        tools.retain(|tool| {
            tool["name"]
                .as_str()
                .map(|name| !is_web_tool(name))
                .unwrap_or(true)
        });
    }
    crate::read_only_surface(&mut tools, crate::read_only());
    tools
}

/// Render `tools` as text: a `web tools=<n>` header, then one line per name in
/// input order. This is a pure formatter — it neither filters nor sorts names,
/// so whatever the caller passes is what is shown. An empty slice renders as
/// the single line `web tools=0`.
pub fn render_web_tools(tools: &[String]) -> String {
    let mut lines = Vec::with_capacity(tools.len() + 1);
    lines.push(format!("web tools={}", tools.len()));
    lines.extend(tools.iter().cloned());
    lines.join("\n")
}

/// One shaped search hit. Kept as a plain struct so shaping is testable without
/// a network call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebResult {
    /// Human-readable result title.
    pub title: String,
    /// Absolute URL of the result.
    pub url: String,
    /// Short snippet of the page.
    pub snippet: String,
}

impl WebResult {
    fn into_value(self) -> Value {
        json!({"title": self.title, "url": self.url, "snippet": self.snippet})
    }
}

/// Run a reqwest future from a synchronous tool body.
///
/// `tools_call` is deliberately synchronous and can be entered from a tokio
/// worker, so neither `Runtime::new().block_on` nor `Handle::block_on` is safe
/// here. A short-lived current-thread runtime on its own OS thread is: it keeps
/// the existing dispatcher shape and still honours reqwest's own timeout.
fn run_on_runtime<F, T>(future: F) -> Result<T>
where
    F: Future<Output = Result<T>> + Send + 'static,
    T: Send + 'static,
{
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("tokio current-thread runtime")
                    .block_on(future)
            })
            .join()
            .expect("web research worker panicked")
    })
}

fn client() -> Result<Client> {
    Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT)
        // A proxy env var must not turn a public URL into a request to an
        // internal endpoint; the CLI strips these at startup, but this crate
        // can be embedded in a host that does not.
        .no_proxy()
        .user_agent(USER_AGENT)
        // Redirects are followed by hand in `get_following_redirects`, where
        // every hop gets the full DNS-resolving validation. A policy callback
        // cannot resolve DNS without stalling the request, and a hostname
        // that resolves public once can resolve private at connect time.
        .redirect(Policy::none())
        .build()
        .context("building web research HTTP client")
}

/// GET `url`, following at most five redirects by hand. Each hop is a new
/// URL chosen by a remote server, so it goes through `validate_url` — the
/// full check with fresh DNS resolution — before any socket is opened.
async fn get_following_redirects(client: &Client, mut url: Url) -> Result<reqwest::Response> {
    for _ in 0..=5 {
        let response = client.get(url.clone()).send().await?;
        if !response.status().is_redirection() {
            return Ok(response);
        }
        let Some(location) = response.headers().get(reqwest::header::LOCATION) else {
            return Ok(response);
        };
        let location = location
            .to_str()
            .context("redirect location was not text")?;
        let next = url
            .join(location)
            .context("redirect location was not a URL")?;
        url = validate_url(next.as_str())?;
    }
    bail!("too many redirects")
}

/// Ranges an ordinary web fetch must never reach. Mirrors `net_guard`, with
/// loopback included because web research has no "explicit local endpoint"
/// use case.
fn is_disallowed(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.is_multicast()
                || ip.is_documentation()
        }
        IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
        }
    }
}

/// Literal checks only: safe to call in a redirect callback and in tests with
/// no DNS. Hostnames known to be local (`.localhost`, `.local`, `.internal`)
/// and the cloud metadata name are refused before resolution.
fn validate_url_static(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|error| anyhow::anyhow!("not a URL: {error}"))?;
    if !url.username().is_empty() || url.password().is_some() {
        bail!("URLs with embedded credentials are refused");
    }
    if url.scheme() != "https" {
        bail!(
            "only https URLs are allowed for web research, got {:?}",
            url.scheme()
        );
    }
    let host = url
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("the URL has no host"))?
        // `Url::host_str` keeps IPv6 brackets; net_guard strips them too.
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty() {
        bail!("the URL has no host");
    }
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host == "metadata.google.internal"
    {
        bail!("host {host} is local or reserved; refusing the request");
    }
    if let Ok(ip) = host.parse::<IpAddr>()
        && is_disallowed(ip)
    {
        bail!("host {host} is a private, loopback or reserved address; refusing the request");
    }
    Ok(url)
}

/// Strict pre-request check: literal rules plus DNS refusal. Called before
/// every `web_fetch`, never after a socket has been opened.
pub(crate) fn validate_url(raw: &str) -> Result<Url> {
    let url = validate_url_static(raw)?;
    let host = url
        .host_str()
        .unwrap_or_default()
        .trim_start_matches('[')
        .trim_end_matches(']');
    if host.parse::<IpAddr>().is_ok() {
        return Ok(url);
    }
    let port = url.port_or_known_default().unwrap_or(443);
    let addresses = (host, port)
        .to_socket_addrs()
        .with_context(|| format!("cannot resolve {host}"))?;
    let count = addresses.len();
    if count == 0 {
        bail!("{host} resolved to no addresses");
    }
    for address in addresses {
        if is_disallowed(address.ip()) {
            bail!("{host} resolves to a private or loopback address; refusing the request");
        }
    }
    Ok(url)
}

/// Read at most `max` bytes, reporting whether the body was cut short. Dropping
/// the response after the cap keeps one huge page from becoming a memory spike.
async fn read_bounded(mut response: reqwest::Response, max: usize) -> Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > max {
            let room = max.saturating_sub(bytes.len());
            bytes.extend_from_slice(&chunk[..room]);
            return Ok((bytes, true));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((bytes, false))
}

fn bound_text(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
}

fn bound_text_with_flag(text: &str, max: usize) -> (String, bool) {
    let mut out = String::new();
    for (index, ch) in text.chars().enumerate() {
        if index >= max {
            return (out, true);
        }
        out.push(ch);
    }
    (out, false)
}

fn exa_key() -> Option<String> {
    std::env::var("MEMNOTH_EXA_API_KEY")
        .ok()
        .map(|key| key.trim().to_owned())
        .filter(|key| !key.is_empty())
}

fn direct_enabled() -> bool {
    matches!(
        std::env::var("MEMNOTH_WEB_DIRECT").as_deref(),
        Ok("1") | Ok("true") | Ok("yes") | Ok("on")
    )
}

/// `web_search` body. Query and bound are read on the caller thread so the
/// async block owns plain strings and can be sent to the worker runtime.
pub(crate) fn web_search(args: &Value) -> Result<Value> {
    let query = crate::arg_str(args, "query")?.trim().to_owned();
    if query.is_empty() {
        bail!("`query` must be a non-empty string");
    }
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_RESULTS as u64)
        .clamp(1, MAX_RESULTS as u64) as usize;
    let key = exa_key();
    run_on_runtime(async move { search_async(query, limit, key).await })
}

async fn search_async(query: String, limit: usize, key: Option<String>) -> Result<Value> {
    let client = client()?;
    if let Some(key) = key {
        let response = client
            .post(EXA_URL)
            .bearer_auth(key)
            .json(&json!({"query": query, "numResults": limit}))
            .send()
            .await
            .context("Exa search request failed")?;
        let response = response
            .error_for_status()
            .context("Exa search refused the request")?;
        let (bytes, truncated) = read_bounded(response, MAX_SEARCH_BYTES).await?;
        let value: Value = serde_json::from_slice(&bytes).context("Exa search was not JSON")?;
        return Ok(search_payload(
            "exa",
            &query,
            parse_exa(&value, limit),
            truncated,
        ));
    }
    let mut ddg_url = Url::parse(DDG_URL).context("DuckDuckGo endpoint was not a URL")?;
    ddg_url.query_pairs_mut().append_pair("q", &query);
    let response = get_following_redirects(&client, ddg_url)
        .await
        .context("DuckDuckGo search request failed")?;
    let response = response
        .error_for_status()
        .context("DuckDuckGo search refused the request")?;
    let (bytes, truncated) = read_bounded(response, MAX_SEARCH_BYTES).await?;
    let html = String::from_utf8_lossy(&bytes);
    Ok(search_payload(
        "duckduckgo",
        &query,
        parse_duckduckgo_html(&html, limit),
        truncated,
    ))
}

/// Shape a search payload. The source is always named: an Exa answer and a
/// keyless HTML scrape are not interchangeable evidence.
fn search_payload(source: &str, query: &str, results: Vec<WebResult>, truncated: bool) -> Value {
    let count = results.len();
    let shaped: Vec<Value> = results.into_iter().map(WebResult::into_value).collect();
    json!({
        "source": source,
        "query": query,
        "count": count,
        "results": shaped,
        "truncated": truncated,
    })
}

/// Shape Exa's response. `text` is the common field; some plans return
/// `snippet` instead, and both are accepted.
fn parse_exa(value: &Value, limit: usize) -> Vec<WebResult> {
    let Some(rows) = value.get("results").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| {
            let url = bound_text(
                row.get("url").and_then(Value::as_str).unwrap_or(""),
                URL_CHARS,
            );
            if url.is_empty() {
                return None;
            }
            let snippet_source = row
                .get("text")
                .or_else(|| row.get("snippet"))
                .and_then(Value::as_str)
                .unwrap_or("");
            Some(WebResult {
                title: bound_text(
                    row.get("title").and_then(Value::as_str).unwrap_or(""),
                    TITLE_CHARS,
                ),
                url,
                snippet: bound_text(snippet_source, SNIPPET_CHARS),
            })
        })
        .take(limit)
        .collect()
}

/// Decode the few HTML entities DDG emits, without pulling in a parser crate.
fn unescape(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

fn strip_tags(inner: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in inner.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    unescape(&out)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn attr_value(attrs: &str, name: &str) -> String {
    for quote in ['"', '\''] {
        let needle = format!("{name}={quote}");
        if let Some(start) = attrs.find(&needle)
            && let Some(end) = attrs[start + needle.len()..].find(quote)
        {
            return unescape(&attrs[start + needle.len()..start + needle.len() + end]);
        }
    }
    String::new()
}

/// DDG wraps outbound links in a `uddg` redirect; surface the real target.
fn decode_ddg_url(href: &str) -> String {
    let full = if href.starts_with("//") {
        format!("https:{href}")
    } else {
        href.to_owned()
    };
    if let Ok(url) = Url::parse(&full) {
        if url
            .host_str()
            .is_some_and(|host| host.contains("duckduckgo.com"))
        {
            for (key, value) in url.query_pairs() {
                if key == "uddg" {
                    return bound_text(&value, URL_CHARS);
                }
            }
        }
        return bound_text(url.as_str(), URL_CHARS);
    }
    bound_text(&full, URL_CHARS)
}

/// Collect `(attributes, inner text)` for every anchor in a DDG results page.
fn anchor_tags(html: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<a ") {
        let after = &rest[start + 2..];
        let Some(tag_end) = after.find('>') else {
            break;
        };
        let attrs = &after[..tag_end];
        let body = &after[tag_end + 1..];
        let Some(anchor_end) = body.find("</a>") else {
            break;
        };
        out.push((attrs.to_owned(), body[..anchor_end].to_owned()));
        rest = &body[anchor_end + 4..];
    }
    out
}

/// DDG renders snippets in `<a>` or `<div>` elements; match the opening tag
/// so a nested `</b>` inside the snippet does not end it early.
fn snippet_texts(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(index) = rest.find("result__snippet") {
        let Some(tag_start) = rest[..index].rfind('<') else {
            break;
        };
        let opening = &rest[tag_start..];
        let Some(tag_end) = opening.find('>') else {
            break;
        };
        let name: String = opening[1..]
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect();
        let body = &opening[tag_end + 1..];
        let close = format!("</{name}");
        let Some(end) = body.find(&close) else {
            break;
        };
        let text = strip_tags(&body[..end]);
        if !text.is_empty() {
            out.push(bound_text(&text, SNIPPET_CHARS));
        }
        rest = &body[end + close.len()..];
    }
    out
}

/// Keyless search: title/url/snippet from DDG's HTML endpoint, bounded and in
/// document order. Snippets are paired with results by position.
fn parse_duckduckgo_html(html: &str, limit: usize) -> Vec<WebResult> {
    let snippets = snippet_texts(html);
    let mut results: Vec<WebResult> = Vec::new();
    for (attrs, inner) in anchor_tags(html) {
        if !attrs.contains("result__a") {
            continue;
        }
        let text = strip_tags(&inner);
        let href = attr_value(&attrs, "href");
        if !text.is_empty() && !href.is_empty() {
            results.push(WebResult {
                title: bound_text(&text, TITLE_CHARS),
                url: decode_ddg_url(&href),
                snippet: String::new(),
            });
        }
    }
    for (index, result) in results.iter_mut().enumerate() {
        if let Some(snippet) = snippets.get(index) {
            result.snippet.clone_from(snippet);
        }
    }
    results.truncate(limit);
    results
}

/// `web_fetch` body. Validation happens before this function is entered.
pub(crate) fn web_fetch(args: &Value) -> Result<Value> {
    let requested = crate::arg_str(args, "url")?.trim().to_owned();
    let url = validate_url(&requested)?;
    let direct = direct_enabled();
    let target = if direct {
        url.to_string()
    } else {
        format!("{JINA_PREFIX}{url}")
    };
    let source = if direct { "direct" } else { "jina" };
    run_on_runtime(async move { fetch_async(target, requested, source).await })
}

async fn fetch_async(target: String, requested: String, source: &'static str) -> Result<Value> {
    let client = client()?;
    let target_url = Url::parse(&target).context("fetch target was not a URL")?;
    let response = get_following_redirects(&client, target_url)
        .await
        .with_context(|| format!("web fetch via {source} failed"))?;
    let status = response.status();
    if !status.is_success() {
        let (bytes, _) = read_bounded(response, 512).await?;
        bail!(
            "web fetch via {source} returned HTTP {status}: {}",
            bound_text(&String::from_utf8_lossy(&bytes), 160)
        );
    }
    let (bytes, body_truncated) = read_bounded(response, MAX_FETCH_BYTES).await?;
    let raw = String::from_utf8_lossy(&bytes);
    let (title, body) = title_and_text(&raw, source == "jina");
    let (text, char_truncated) = bound_text_with_flag(&body, MAX_FETCH_CHARS);
    Ok(json!({
        "source": source,
        "url": requested,
        "title": title,
        "text": text,
        "chars": text.chars().count(),
        "truncated": body_truncated || char_truncated,
    }))
}

/// Jina prepends metadata lines (`Title:`, `URL Source:`, `Markdown Content:`).
/// Keep the page body, lift the title when it is present, and leave a direct
/// response untouched.
fn title_and_text(text: &str, jina: bool) -> (Option<String>, String) {
    if !jina {
        return (None, text.trim().to_owned());
    }
    let mut title = None;
    let mut lines = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if title.is_none()
            && let Some(value) = trimmed.strip_prefix("Title:")
        {
            let value = bound_text(value, TITLE_CHARS);
            if !value.is_empty() {
                title = Some(value);
                continue;
            }
        }
        if trimmed.starts_with("URL Source:") || trimmed.starts_with("Markdown Content:") {
            continue;
        }
        lines.push(line);
    }
    if title.is_none() {
        title = lines.iter().find_map(|line| {
            line.trim()
                .strip_prefix("# ")
                .map(|value| bound_text(value, TITLE_CHARS))
        });
    }
    (title, lines.join("\n").trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_url_check_refuses_private_loopback_and_non_https() {
        for refused in [
            "http://example.com/page",
            "ftp://example.com/file",
            "https://127.0.0.1:8080",
            "https://localhost/page",
            "https://service.local/page",
            "https://host.internal/page",
            "https://10.0.0.1",
            "https://172.16.0.1",
            "https://192.168.1.1",
            "https://169.254.169.254/latest/meta-data",
            "https://0.0.0.0",
            "https://224.0.0.1",
            "https://198.51.100.10",
            "https://[::1]",
            "https://[fc00::1]",
            "https://user:secret@example.com",
            "not a url",
        ] {
            assert!(
                validate_url_static(refused).is_err(),
                "{refused} must be refused"
            );
        }
        for allowed in [
            "https://example.com/page?q=1",
            "https://api.exa.ai/search",
            "https://r.jina.ai/https://example.com",
        ] {
            assert!(
                validate_url_static(allowed).is_ok(),
                "{allowed} must be allowed"
            );
        }
    }

    #[test]
    fn duckduckgo_html_is_shaped_bounded_and_label_free() {
        let html = r#"
          <a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fone&amp;rut=abc">First &amp; best</a>
          <div class="result__snippet">A <b>snippet</b> with &quot;quotes&quot;</div>
          <a rel="nofollow" class="result__a" href="https://second.example/two">Second</a>
          <a class="result__snippet">Second snippet</a>
        "#;
        let results = parse_duckduckgo_html(html, 10);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].title, "First & best");
        assert_eq!(results[0].url, "https://example.com/one");
        assert_eq!(results[0].snippet, "A snippet with \"quotes\"");
        assert_eq!(results[1].title, "Second");
        assert_eq!(results[1].snippet, "Second snippet");
        let one = parse_duckduckgo_html(html, 1);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].title, "First & best");
    }

    #[test]
    fn exa_rows_are_bounded_and_the_payload_names_its_source() {
        let value = json!({"results": [
            {"title": "A", "url": "https://a.example", "text": "alpha"},
            {"title": "B", "url": "https://b.example", "snippet": "beta"},
            {"title": "No URL", "snippet": "skipped"}
        ]});
        let results = parse_exa(&value, 2);
        assert_eq!(results.len(), 2);
        let payload = search_payload("exa", "query", results, false);
        assert_eq!(payload["source"], "exa");
        assert_eq!(payload["count"], 2);
        assert_eq!(payload["results"][1]["snippet"], "beta");
        let long = "x".repeat(SNIPPET_CHARS + 50);
        let bounded = parse_exa(
            &json!({"results": [{"url": "https://a.example", "text": long}]}),
            1,
        );
        assert_eq!(bounded[0].snippet.chars().count(), SNIPPET_CHARS);
    }

    #[test]
    fn text_bounding_is_on_char_boundaries_and_reports_truncation() {
        let (text, truncated) = bound_text_with_flag("héllo wörld", 6);
        assert_eq!(text, "héllo ");
        assert!(truncated);
        let (text, truncated) = bound_text_with_flag("short", 10);
        assert_eq!(text, "short");
        assert!(!truncated);
    }

    #[test]
    fn jina_metadata_is_lifted_without_losing_the_body() {
        let raw = "Title: Example\nURL Source: https://example.com\nMarkdown Content:\n# Heading\nBody line";
        let (title, body) = title_and_text(raw, true);
        assert_eq!(title.as_deref(), Some("Example"));
        assert_eq!(body, "# Heading\nBody line");
        let (direct_title, direct_body) = title_and_text("Title: unchanged", false);
        assert_eq!(direct_title, None);
        assert_eq!(direct_body, "Title: unchanged");
    }

    #[test]
    fn the_two_names_are_recognised_as_web_tools() {
        assert!(is_web_tool("web_search"));
        assert!(is_web_tool("web_fetch"));
        assert!(!is_web_tool("mem_search"));
    }

    #[test]
    fn render_web_tools_is_exact_and_preserves_input_order() {
        let tools = vec![
            "web_search".to_string(),
            "mem_search".to_string(),
            "web_fetch".to_string(),
        ];
        assert_eq!(
            render_web_tools(&tools),
            "web tools=3\nweb_search\nmem_search\nweb_fetch"
        );
    }

    #[test]
    fn render_web_tools_empty_is_zero() {
        assert_eq!(render_web_tools(&[]), "web tools=0");
    }
}
