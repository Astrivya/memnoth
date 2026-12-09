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

fn enabled() -> Result<()> {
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
        .redirect(crate::net_guard::redirect_policy())
        .no_proxy()
        .build()
        .context("cannot build the web research client")
}

/// One search hit, before it is shaped for the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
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
    let body = json!({ "query": query, "numResults": limit });
    let response = client()?
        .post(URL)
        .header("authorization", format!("Bearer {key}"))
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .with_context(|| format!("cannot reach {URL}"))?;
    let status = response.status();
    let text = response.text().context("cannot read the Exa reply")?;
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
    crate::net_guard::validate_before_request(url.as_str())
        .map_err(|error| anyhow::anyhow!("refusing the search request: {error}"))?;
    let text = client()?
        .get(url)
        .send()
        .context("cannot reach the search endpoint")?
        .text()
        .context("cannot read the search reply")?;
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
fn refuse_private(url: &reqwest::Url) -> Result<()> {
    use std::net::IpAddr;
    if url.scheme() != "https" {
        bail!("web research only fetches https URLs");
    }
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let literal = bare.parse::<IpAddr>().ok();
    let forbidden = literal.is_some_and(|ip| match ip {
        IpAddr::V4(ip) => {
            ip.is_private() || ip.is_link_local() || ip.is_loopback() || ip.is_unspecified()
        }
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unspecified(),
    }) || matches!(host.as_str(), "localhost")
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
    let response = client()?
        .get(&target)
        .send()
        .with_context(|| format!("cannot fetch {target}"))?;
    let final_url = response.url().to_string();
    let status = response.status();
    let text = response.text().context("cannot read the page")?;
    if !status.is_success() {
        bail!("{final_url} answered {status}: {}", clip(&text, 200));
    }
    Ok(format!(
        "Fetched {final_url}{}\n\n{}",
        if jina { " through Jina reader" } else { "" },
        clip(&text, FETCH_MAX_CHARS)
    ))
}

#[cfg(test)]
mod web_research_tests {
    use super::*;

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
