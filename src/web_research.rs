//! Web research for the agent: a search tool and a page reader.
//!
//! Both are opt-in. `MEMNOTH_WEB_RESEARCH=1` is the only switch that enables
//! them; without it every call refuses, so a model cannot quietly turn a local
//! session into a networked one. Consent is still asked at the approval gate —
//! this module only decides *how* a permitted request reaches the internet.
//!
//! Search uses Exa when `MEMNOTH_EXA_API_KEY` is set, otherwise DuckDuckGo's
//! HTML endpoint. Page reads use Jina reader when `MEMNOTH_JINA_READER=1`,
//! otherwise a direct GET. Every outbound URL goes through [`crate::net_guard`]
//! immediately before the request, including the URL the person supplied when
//! Jina is the transport: a reader must not become a way round SSRF.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::time::Duration;

/// Default number of search results.
pub const DEFAULT_SEARCH_LIMIT: usize = 5;
/// Hard ceiling, so one call cannot fill the model's context with links.
pub const MAX_SEARCH_LIMIT: usize = 10;
/// Ceiling on the shaped search JSON, note included.
const SEARCH_MAX_CHARS: usize = 6000;
/// Ceiling on one returned page, note included.
const FETCH_MAX_CHARS: usize = 12_000;
/// Every request in this module has the same short budget.
const TIMEOUT_SECONDS: u64 = 15;
/// Redirects are followed manually (see [`send_with_redirects`]): at most
/// this many hops, each re-validated through the full request path.
const MAX_REDIRECTS: usize = 5;
/// Hard cap on one response body, read with `take(cap + 1)` so an oversized
/// reply is detected without ever holding it in memory. Search JSON and
/// DuckDuckGo HTML need far less; a fetched page is clipped to
/// [`FETCH_MAX_CHARS`] for the model afterwards anyway.
const MAX_BODY_BYTES: u64 = 512 * 1024;

pub(crate) fn enabled() -> Result<()> {
    if std::env::var_os("MEMNOTH_WEB_RESEARCH").is_some_and(|value| value == "1") {
        Ok(())
    } else {
        bail!(
            "web research is off. Set MEMNOTH_WEB_RESEARCH=1 for this run and try again; \
             no request left this machine"
        )
    }
}

fn client() -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(TIMEOUT_SECONDS))
        .user_agent(concat!("memnoth/", env!("CARGO_PKG_VERSION")))
        // No auto-redirects: a `Location` is a new URL chosen by a remote
        // server and must go through `validate_before_request` (fresh DNS)
        // like any other hop — see `send_with_redirects`.
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .context("cannot build the web research client")
}

/// Read a response body bounded to `cap` bytes, saying whether it was cut.
///
/// Reads `cap + 1` at most: if the extra byte exists the body was larger than
/// the cap and the caller must not treat the prefix as the whole reply
/// (search JSON refuses it; a fetched page is clipped and labelled).
fn read_bounded_text(response: reqwest::blocking::Response, cap: u64) -> Result<(String, bool)> {
    use std::io::Read;
    let mut bytes = Vec::new();
    response
        .take(cap.saturating_add(1))
        .read_to_end(&mut bytes)
        .context("cannot read the response body")?;
    Ok(truncate_bytes_to_text(&bytes, cap))
}

/// `(text, truncated)` for the first `cap` bytes, lossy at a cut codepoint.
fn truncate_bytes_to_text(bytes: &[u8], cap: u64) -> (String, bool) {
    let cap = cap as usize;
    let truncated = bytes.len() > cap;
    let take = if truncated { cap } else { bytes.len() };
    (
        String::from_utf8_lossy(&bytes[..take]).into_owned(),
        truncated,
    )
}

/// Resolve a `Location` against the URL that produced it.
fn next_redirect_url(current: &reqwest::Url, location: &str) -> Result<reqwest::Url> {
    current
        .join(location)
        .with_context(|| format!("the server redirected to an unparsable Location: {location:?}"))
}

/// Send one request, following redirects **manually**: every hop (the first
/// included) goes through `validate_before_request` — fresh DNS, private and
/// loopback answers refused — plus the caller's `extra` check when given
/// (`fetch` adds `refuse_private` per hop, because `net_guard` permits a
/// literal loopback that web research must never browse to).
///
/// `make` builds a fresh request for the hop URL, so a re-issued POST keeps
/// its body. A POST is only re-issued on 307/308; a 301/302/303 would turn
/// it into a GET the server did not ask this code to invent, so it refuses.
fn send_with_redirects<F>(
    initial: &str,
    is_post: bool,
    extra: Option<fn(&reqwest::Url) -> Result<()>>,
    mut make: F,
) -> Result<(reqwest::blocking::Response, reqwest::Url)>
where
    F: FnMut(&reqwest::Url) -> reqwest::blocking::RequestBuilder,
{
    let mut current = initial.to_string();
    for hop in 0..=MAX_REDIRECTS {
        let validated = crate::net_guard::validate_before_request(&current)
            .map_err(|error| anyhow::anyhow!("refusing the request to {current}: {error}"))?;
        if let Some(extra) = extra {
            extra(&validated)?;
        }
        let response = make(&validated)
            .send()
            .with_context(|| format!("cannot reach {validated}"))?;
        let status = response.status().as_u16();
        if ![301, 302, 303, 307, 308].contains(&status) {
            return Ok((response, validated));
        }
        let Some(location) = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
        else {
            return Ok((response, validated));
        };
        if hop == MAX_REDIRECTS {
            bail!("too many redirects (>{MAX_REDIRECTS}) starting at {initial}");
        }
        if is_post && status != 307 && status != 308 {
            bail!(
                "refusing a {status} redirect of a POST to {location:?}: \
                 only 307/308 preserve the request body"
            );
        }
        current = next_redirect_url(&validated, &location)?.to_string();
    }
    bail!("too many redirects starting at {initial}")
}

/// One search hit, before it is shaped for the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// Number of source records, duplicates included.
///
/// Pure: no network, no environment, no mutation.
pub fn source_count(sources: &[Hit]) -> usize {
    sources.len()
}

/// Lowercased host of a URL with a leading `www.` and any trailing dot removed,
/// or `None` when the URL has no parseable host. Used only for counting
/// distinct domains; it never builds or sends a request.
fn normalized_host(url: &str) -> Option<String> {
    let host = reqwest::Url::parse(url)
        .ok()?
        .host_str()?
        .to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let host = host.trim_end_matches('.');
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

/// A compact, pure summary: count every source and the distinct hosts behind
/// them. Sources come from the existing `url` field; a URL with no parseable
/// host still counts as a source but adds no domain.
pub fn render_source_summary(sources: &[Hit]) -> String {
    let mut domains = std::collections::BTreeSet::new();
    for hit in sources {
        if let Some(host) = normalized_host(&hit.url) {
            domains.insert(host);
        }
    }
    format!("sources={} domains={}", sources.len(), domains.len())
}

/// Sorted, lowercased, distinct hosts behind the hits' `url` fields.
///
/// Pure: no network, no environment, no mutation. Built on [`normalized_host`],
/// so the same case/`www.`/trailing-dot rules apply: hosts are lowercased with
/// a leading `www.` and any trailing dot removed, URLs with no parseable host
/// are skipped, and duplicates collapse. `BTreeSet` gives ascending order.
pub fn distinct_domains(hits: &[Hit]) -> Vec<String> {
    let mut domains = std::collections::BTreeSet::new();
    for hit in hits {
        if let Some(host) = normalized_host(&hit.url) {
            domains.insert(host);
        }
    }
    domains.into_iter().collect()
}

/// Bound one string to `limit` characters, saying so when it was cut.
fn clip(text: &str, limit: usize) -> String {
    let clean = text.trim();
    if clean.chars().count() <= limit {
        return clean.to_string();
    }
    let note = " … truncated";
    let take = limit.saturating_sub(note.chars().count());
    format!("{}{note}", clean.chars().take(take).collect::<String>())
}

/// Shape hits into one bounded JSON envelope with an honest source label.
///
/// Pure on purpose: a test can prove the byte ceiling and the labels without
/// reaching a search provider.
pub fn shape_results(source: &str, query: &str, hits: &[Hit]) -> String {
    let mut out = format!(
        "{{\"source\":{},\"query\":{},\"results\":[",
        json!(source),
        json!(clip(query, 200))
    );
    let mut used = out.chars().count();
    let mut shown = 0usize;
    for hit in hits.iter().take(MAX_SEARCH_LIMIT) {
        let row = json!({
            "title": clip(&hit.title, 200),
            "url": clip(&hit.url, 400),
            "snippet": clip(&hit.snippet, 400),
        })
        .to_string();
        let piece = if shown == 0 { row } else { format!(",{row}") };
        if used + piece.chars().count() + 2 > SEARCH_MAX_CHARS {
            break;
        }
        out.push_str(&piece);
        used += piece.chars().count();
        shown += 1;
    }
    out.push(']');
    if shown < hits.len() {
        out.push_str(&format!(
            ",\"note\":{}",
            json!(format!(
                "{} more results omitted to keep this bounded",
                hits.len() - shown
            ))
        ));
    } else if hits.is_empty() {
        out.push_str(
            ",\"note\":\"No results were returned; say so rather than inventing sources.\"",
        );
    }
    out.push('}');
    out
}

/// Search the web. `limit` is clamped to 1…[`MAX_SEARCH_LIMIT`].
pub fn search(query: &str, limit: usize) -> Result<String> {
    enabled()?;
    let query = query.trim();
    if query.is_empty() {
        bail!("web_search needs a non-empty query");
    }
    let limit = limit.clamp(1, MAX_SEARCH_LIMIT);
    let (source, hits) = if let Ok(key) = std::env::var("MEMNOTH_EXA_API_KEY")
        && !key.trim().is_empty()
    {
        ("exa", exa(query, limit, key.trim())?)
    } else {
        ("duckduckgo", duckduckgo(query, limit)?)
    };
    Ok(shape_results(source, query, &hits))
}

fn exa(query: &str, limit: usize, key: &str) -> Result<Vec<Hit>> {
    const URL: &str = "https://api.exa.ai/search";
    crate::net_guard::validate_before_request(URL)
        .map_err(|error| anyhow::anyhow!("refusing the Exa request: {error}"))?;
    let body = json!({ "query": query, "numResults": limit }).to_string();
    let http = client()?;
    let (response, _) = send_with_redirects(URL, true, None, |url| {
        http.post(url.clone())
            .header("authorization", format!("Bearer {key}"))
            .header("content-type", "application/json")
            .body(body.clone())
    })?;
    let status = response.status();
    let (text, truncated) = read_bounded_text(response, MAX_BODY_BYTES)?;
    if truncated {
        bail!(
            "Exa answered {status} with more than {MAX_BODY_BYTES} bytes; \
             refusing a truncated JSON reply"
        );
    }
    if !status.is_success() {
        bail!("Exa answered {status}: {}", clip(&text, 200));
    }
    let value: Value = serde_json::from_str(&text).context("Exa did not answer with JSON")?;
    let rows = value["results"].as_array().cloned().unwrap_or_default();
    Ok(rows
        .iter()
        .map(|row| Hit {
            title: row["title"].as_str().unwrap_or("").to_string(),
            url: row["url"].as_str().unwrap_or("").to_string(),
            snippet: row["text"]
                .as_str()
                .or_else(|| row["snippet"].as_str())
                .unwrap_or("")
                .to_string(),
        })
        .filter(|hit| !hit.url.is_empty())
        .collect())
}

fn duckduckgo(query: &str, limit: usize) -> Result<Vec<Hit>> {
    let mut url = reqwest::Url::parse("https://html.duckduckgo.com/html/")
        .context("cannot build the DuckDuckGo URL")?;
    url.query_pairs_mut().append_pair("q", query);
    let http = client()?;
    let (response, _) =
        send_with_redirects(url.as_str(), false, None, |hop| http.get(hop.clone()))?;
    // A truncated HTML reply still yields its complete leading hits; the
    // bounded read is what matters, not refusing the page.
    let (text, _truncated) = read_bounded_text(response, MAX_BODY_BYTES)?;
    Ok(parse_duckduckgo(&text, limit))
}

/// Pull titles, URLs and snippets out of DuckDuckGo's HTML without a parser
/// dependency. Kept separate so a canned page can be tested offline.
fn parse_duckduckgo(html: &str, limit: usize) -> Vec<Hit> {
    let mut hits = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find("class=\"result__a\"") {
        let anchor = &rest[at..];
        let Some(href_at) = anchor.find("href=\"") else {
            break;
        };
        let after_href = &anchor[href_at + 6..];
        let Some(href_end) = after_href.find('"') else {
            break;
        };
        let href = &after_href[..href_end];
        let after_href = &after_href[href_end + 1..];
        let Some(close) = after_href.find("</a>") else {
            break;
        };
        let title = plain(&after_href[..close]);
        let snippet = rest
            .find("class=\"result__snippet\"")
            .map(|at| &rest[at..])
            .and_then(|tail| {
                let after = tail.find('>')? + 1;
                let end = tail[after..].find("</a>")? + after;
                Some(plain(&tail[after..end]))
            })
            .unwrap_or_default();
        let url = decode_ddg_url(href);
        if !title.is_empty() && !url.is_empty() {
            hits.push(Hit {
                title,
                url,
                snippet,
            });
            if hits.len() >= limit {
                break;
            }
        }
        rest = &after_href[close + 4..];
    }
    hits
}

/// DuckDuckGo wraps destinations in a redirect whose `uddg` query parameter
/// holds the real URL. Unwrap it; never create a request from it here.
fn decode_ddg_url(href: &str) -> String {
    let full = if href.starts_with("//") {
        format!("https:{href}")
    } else {
        href.to_string()
    };
    reqwest::Url::parse(&full)
        .ok()
        .and_then(|url| {
            url.query_pairs()
                .find(|(key, _)| key == "uddg")
                .map(|(_, value)| value.into_owned())
        })
        .unwrap_or(full)
}

/// Strip tags and decode the few entities the result pages actually use.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for ch in text.chars() {
        match ch {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Web research is stricter than a local provider: no literal loopback, no
/// private ranges, no plaintext. `net_guard` permits explicit loopback for
/// provider endpoints, which must never become a browsing target.
pub(crate) fn refuse_private(url: &reqwest::Url) -> Result<()> {
    use std::net::IpAddr;
    if url.scheme() != "https" {
        bail!("web research only fetches https URLs");
    }
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    // A zoned literal names a local interface (`fe80::1%25eth0`): strip the
    // zone only to *classify* it, then refuse it — web research never browses
    // to a link-local target however it is spelled.
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let zoned = bare.contains('%');
    let bare = bare.split('%').next().unwrap_or(bare);
    let literal = bare.parse::<IpAddr>().ok();
    let forbidden = zoned
        || literal.is_some_and(|ip| match ip {
            IpAddr::V4(ip) => {
                ip.is_private() || ip.is_link_local() || ip.is_loopback() || ip.is_unspecified()
            }
            IpAddr::V6(ip) => {
                ip.is_loopback()
                    || ip.is_unspecified()
                    || ip.is_unicast_link_local()
                    || ip.is_unique_local()
            }
        })
        || matches!(host.as_str(), "localhost")
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal");
    if forbidden {
        bail!("refusing web_fetch: {host} is a private or local target");
    }
    Ok(())
}

/// Read one page. The final URL is printed so a redirected source is visible.
pub fn fetch(url: &str) -> Result<String> {
    enabled()?;
    let url = url.trim();
    if url.is_empty() {
        bail!("web_fetch needs a non-empty url");
    }
    // The person's URL is checked even when Jina does the fetching: a reader
    // must never become a proxy into loopback or private networks.
    let validated = crate::net_guard::validate_before_request(url)
        .map_err(|error| anyhow::anyhow!("refusing web_fetch: {error}"))?;
    refuse_private(&validated)?;
    let jina = std::env::var_os("MEMNOTH_JINA_READER").is_some_and(|value| value == "1");
    let target = if jina {
        let reader = format!("https://r.jina.ai/{validated}");
        crate::net_guard::validate_before_request(&reader)
            .map_err(|error| anyhow::anyhow!("refusing the Jina request: {error}"))?;
        reader
    } else {
        validated.to_string()
    };
    let http = client()?;
    // Every hop — including a redirect chosen by the page or by Jina — is
    // re-validated through the full request path and `refuse_private`.
    let (response, final_url) = send_with_redirects(&target, false, Some(refuse_private), |hop| {
        http.get(hop.clone())
    })?;
    let final_url = final_url.to_string();
    let status = response.status();
    let (text, truncated) = read_bounded_text(response, MAX_BODY_BYTES)?;
    if !status.is_success() {
        bail!("{final_url} answered {status}: {}", clip(&text, 200));
    }
    Ok(format!(
        "Fetched {final_url}{}\n\n{}{}",
        if jina { " through Jina reader" } else { "" },
        clip(&text, FETCH_MAX_CHARS),
        if truncated {
            format!("\n… truncated (the response exceeded {MAX_BODY_BYTES} bytes)")
        } else {
            String::new()
        }
    ))
}

#[cfg(test)]
mod web_research_tests {
    use super::*;

    fn hit(title: &str, url: &str) -> Hit {
        Hit {
            title: title.into(),
            url: url.into(),
            snippet: String::new(),
        }
    }

    #[test]
    fn source_summary_is_zero_for_no_sources() {
        let none: Vec<Hit> = Vec::new();
        assert_eq!(source_count(&none), 0);
        assert_eq!(render_source_summary(&none), "sources=0 domains=0");
    }

    #[test]
    fn source_summary_deduplicates_hosts_case_and_www_insensitively() {
        let hits = vec![
            hit("a", "https://www.Example.com/a"),
            hit("b", "https://example.com/b"),
            hit("c", "https://WWW.EXAMPLE.COM/c"),
        ];
        assert_eq!(source_count(&hits), 3);
        assert_eq!(render_source_summary(&hits), "sources=3 domains=1");
    }

    #[test]
    fn source_summary_counts_distinct_hosts_in_a_mixed_set() {
        let hits = vec![
            hit("a", "https://example.com/a"),
            hit("b", "https://example.org/b"),
            hit("c", "https://www.example.com/c"),
        ];
        assert_eq!(source_count(&hits), 3);
        assert_eq!(render_source_summary(&hits), "sources=3 domains=2");
    }

    #[test]
    fn distinct_domains_is_sorted_lowercased_and_deduplicated() {
        // (case name, hits, expected domains)
        let cases: Vec<(&str, Vec<Hit>, Vec<&str>)> = vec![
            ("empty", vec![], vec![]),
            (
                "mixed-case",
                vec![hit("a", "https://Example.COM/a")],
                vec!["example.com"],
            ),
            (
                "www",
                vec![hit("a", "https://www.example.com/a")],
                vec!["example.com"],
            ),
            (
                "trailing dot",
                vec![hit("a", "https://example.com./a")],
                vec!["example.com"],
            ),
            (
                "duplicates",
                vec![
                    hit("a", "https://www.Example.com/a"),
                    hit("b", "https://example.com/b"),
                    hit("c", "https://EXAMPLE.COM./c"),
                ],
                vec!["example.com"],
            ),
            (
                "sorted ascending",
                vec![
                    hit("a", "https://z.example.com/a"),
                    hit("b", "https://a.example.org/b"),
                    hit("c", "https://m.example.net/c"),
                ],
                vec!["a.example.org", "m.example.net", "z.example.com"],
            ),
        ];
        for (name, hits, expected) in cases {
            let got = distinct_domains(&hits);
            let expected: Vec<String> = expected.into_iter().map(str::to_string).collect();
            assert_eq!(got, expected, "case {name}");
        }
    }

    #[test]
    fn results_are_bounded_labelled_and_never_silent_about_omissions() {
        let hits = vec![Hit {
            title: "A title".into(),
            url: "https://example.com/a".into(),
            snippet: "A snippet".into(),
        }];
        let text = shape_results("exa", "rust async", &hits);
        assert!(text.contains("\"source\":\"exa\""), "{text}");
        assert!(text.contains("\"url\":\"https://example.com/a\""), "{text}");
        assert!(text.chars().count() < SEARCH_MAX_CHARS);

        let many: Vec<Hit> = (0..40)
            .map(|at| Hit {
                title: format!("title {at}"),
                url: format!("https://example.com/{at}"),
                snippet: "x".repeat(900),
            })
            .collect();
        let text = shape_results("duckduckgo", "q", &many);
        assert!(text.contains("more results omitted"), "{text}");
        assert!(
            text.chars().count() <= SEARCH_MAX_CHARS,
            "{}",
            text.chars().count()
        );
    }

    #[test]
    fn duckduckgo_html_is_parsed_into_cites() {
        let page = r##"
          <a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fone&amp;rut=x">One &amp; Two</a>
          <a class="result__snippet" href="#">The first snippet.</a>
          <a rel="nofollow" class="result__a" href="https://example.org/two">Three</a>
          <a class="result__snippet" href="#">The second snippet.</a>
        "##;
        let hits = parse_duckduckgo(page, 5);
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert_eq!(hits[0].title, "One & Two");
        assert_eq!(hits[0].url, "https://example.com/one");
        assert_eq!(hits[0].snippet, "The first snippet.");
    }

    #[test]
    fn a_body_over_the_cap_is_marked_truncated_not_silently_shortened() {
        let (text, truncated) = truncate_bytes_to_text(b"0123456789", 4);
        assert!(truncated);
        assert_eq!(text, "0123");
        let (text, truncated) = truncate_bytes_to_text(b"0123", 4);
        assert!(!truncated);
        assert_eq!(text, "0123");
        // A cut inside a multi-byte codepoint is lossy, never a panic.
        let (text, truncated) = truncate_bytes_to_text("héllo".as_bytes(), 2);
        assert!(truncated);
        assert!(text.starts_with('h'), "{text:?}");
    }

    #[test]
    fn redirect_locations_resolve_against_the_hop_that_named_them() {
        let base = reqwest::Url::parse("https://example.com/a/b?x=1").unwrap();
        assert_eq!(
            next_redirect_url(&base, "/c").unwrap().as_str(),
            "https://example.com/c"
        );
        assert_eq!(
            next_redirect_url(&base, "https://other.example/d")
                .unwrap()
                .as_str(),
            "https://other.example/d"
        );
        assert!(next_redirect_url(&base, "http://127.0.0.1:9/x").is_ok());
        // The resolved loopback hop is refused by the per-hop private check.
        let hop = next_redirect_url(&base, "http://127.0.0.1:9/x").unwrap();
        assert!(refuse_private(&hop).is_err());
    }

    #[test]
    fn zoned_literals_are_refused_as_local_targets() {
        // The `url` parser itself rejects a zoned literal on this version;
        // where a parser accepts one, `refuse_private` refuses it. Either
        // layer refusing is the property under test.
        if let Ok(url) = reqwest::Url::parse("https://[fe80::1%25eth0]/x") {
            assert!(refuse_private(&url).is_err());
        }
        let v6 = reqwest::Url::parse("https://[fd00::1]/x").unwrap();
        assert!(refuse_private(&v6).is_err(), "unique-local must be refused");
    }

    #[test]
    fn private_targets_are_refused_before_any_request() {
        for raw in [
            "http://127.0.0.1:8080/",
            "https://127.0.0.1/x",
            "https://10.0.0.1/x",
            "https://localhost/x",
            "https://service.internal/x",
        ] {
            let url = reqwest::Url::parse(raw).expect("valid URL");
            assert!(refuse_private(&url).is_err(), "{raw} must never be fetched");
        }
        let file = crate::net_guard::validate_before_request("file:///etc/passwd");
        assert!(file.is_err(), "file URLs must never be fetched");
    }
}
