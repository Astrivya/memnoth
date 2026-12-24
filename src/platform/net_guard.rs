//! Outbound URL policy — the one place a remote endpoint is judged.
//!
//! The product is local-first but not local-only: a provider endpoint receives
//! the prompt, and an MCP URL is written into another program's config. Both
//! are places a typo, a malicious preset or a model suggestion can turn into a
//! request to this machine or a private network, so both go through here.
//! The rule, stated once:
//!
use std::net::{IpAddr, ToSocketAddrs};

/// Strip proxy environment variables so no outbound request can be routed
/// through an attacker-controlled proxy to an internal address.
///
/// Called once at process start, before anything makes a network call.
pub fn strip_proxy_env() {
    for var in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
    ] {
        // Edition 2024 marks environment mutation unsafe: another thread could
        // be reading the environment while this runs. This is called once, from
        // `run`, before any thread or request exists.
        unsafe { std::env::remove_var(var) };
    }
}

/// Validate a URL at config/registration time. Performs no DNS query.
pub fn validate_configured_url(raw: &str) -> Result<reqwest::Url, String> {
    validate_with(raw, false, false)
}

/// Validate a URL immediately before a request. Resolves a domain and refuses
/// a private or loopback answer.
pub fn validate_before_request(raw: &str) -> Result<reqwest::Url, String> {
    validate_with(raw, true, false)
}

/// A provider endpoint the person explicitly allowed onto their local network.
/// This is provider-only: an MCP URL written into another program's config
/// still goes through the strict checker above. Loopback never needs the flag.
pub fn validate_provider_url(raw: &str, allow_local_network: bool) -> Result<reqwest::Url, String> {
    validate_with(raw, false, allow_local_network)
}

/// The request-time half of [`validate_provider_url`].
pub fn validate_provider_before_request(
    raw: &str,
    allow_local_network: bool,
) -> Result<reqwest::Url, String> {
    validate_with(raw, true, allow_local_network)
}

/// How many redirects any client in this product may follow automatically.
pub const MAX_REDIRECTS: usize = 5;

/// A redirect is a new URL chosen by the server, so it gets the *full*
/// request-time check — scheme, userinfo, literal ranges **and a fresh DNS
/// resolution** via [`validate_before_request`]. A name that resolved public
/// for the original request may resolve private for the redirect target, and
/// checking only the literal form is how that second hop reaches loopback.
///
/// Automatic following is capped at [`MAX_REDIRECTS`], and an `https` origin
/// may never downgrade to `http` (loopback included). A refused hop stops
/// the chain and returns the redirect response itself (`attempt.stop()`),
/// never `attempt.error(..)`: callers check the status and render
/// "{host} answered 302: …", which names what happened. An error instead
/// reads as a transport failure, and the provider stream path treats
/// transport failures as retryable fallbacks — masking a refused redirect
/// behind a second POST to the original endpoint. Stopping is equally
/// safe (the hop is never opened) and surfaces truthfully. Callers that
/// need each `Location` themselves — `web_research` does, with
/// `Policy::none()` and a manual loop — should prefer that.
pub fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.stop();
        }
        let downgrades = attempt
            .previous()
            .first()
            .is_some_and(|first| first.scheme() == "https" && attempt.url().scheme() == "http");
        if downgrades {
            return attempt.stop();
        }
        match validate_redirect_target(attempt.url().as_str()) {
            Ok(_) => attempt.follow(),
            Err(_) => attempt.stop(),
        }
    })
}

/// Validate one redirect target through the full request path (DNS included).
pub fn validate_redirect_target(raw: &str) -> Result<reqwest::Url, String> {
    validate_before_request(raw)
}

/// Whether `host` (already lowercased, brackets optional) names loopback
/// literally: `localhost`, a `*.localhost` name, or a loopback IP literal.
pub fn is_loopback_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare == "localhost"
        || bare.ends_with(".localhost")
        || bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Render one outbound-policy state line: the verdict, then the host it
/// applies to, or `none` when there is no host. Pure — no network, no
/// environment, no global state — so it can be rendered anywhere.
pub fn render_net_guard_state(allowed: bool, host: &str) -> String {
    let verdict = if allowed { "allow" } else { "deny" };
    let shown = if host.trim().is_empty() { "none" } else { host };
    format!("net_guard {verdict} host={shown}")
}

/// The result of splitting hosts by an exact-match allowlist. Pure — no
/// network, no environment, no global state — so it can be computed anywhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetHostVerdict {
    /// Hosts that matched an allowlist entry exactly (case-sensitive).
    pub allowed: Vec<String>,
    /// Hosts that did not match, including every blank host.
    pub denied: Vec<String>,
}

/// Split `hosts` into allowed and denied by exact, case-sensitive membership
/// in `allowlist`. Both buckets keep the input order and every duplicate; no
/// trimming, lowercasing, normalising or DNS lookup is performed. A blank host
/// (`trim().is_empty()`) is always denied, even when the allowlist itself has
/// a blank entry, because an unnamed host can never be an approved endpoint.
pub fn classify_hosts(hosts: &[String], allowlist: &[String]) -> NetHostVerdict {
    let mut allowed = Vec::new();
    let mut denied = Vec::new();
    for host in hosts {
        if host.trim().is_empty() {
            denied.push(host.clone());
        } else if allowlist.iter().any(|entry| entry == host) {
            allowed.push(host.clone());
        } else {
            denied.push(host.clone());
        }
    }
    NetHostVerdict { allowed, denied }
}

/// Validate a control-plane base URL (`MEMNOTH_CLOUD_URL` and friends).
///
/// Stricter than a provider endpoint: `https` only, except `http` to a
/// literal loopback host (the local-dev plane); embedded credentials, a
/// query/fragment, an IPv6 zone id, and private/metadata literals are
/// refused. This is the helper `memnoth-cloud-client` should call from
/// `with_base_url`/`from_env` — see the report for the one-line wiring; the
/// crate-local check there is the interim enforcement.
pub fn validate_cloud_base(raw: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(raw).map_err(|e| format!("not a URL: {e}"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(
            "URLs with embedded credentials are refused; send the token in a header".into(),
        );
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("a cloud base URL must not carry a query or fragment".into());
    }
    let host = url
        .host_str()
        .ok_or_else(|| "the URL has no host".to_string())?
        .to_ascii_lowercase();
    match url.scheme() {
        "https" => {}
        "http" if is_loopback_host(&host) => {}
        other => {
            return Err(format!(
                "cloud base scheme {other:?} is not allowed; use https, or http to a loopback host for a local plane"
            ));
        }
    }
    // Literal-range and zone checks live in validate_with; https to a
    // private/metadata literal is refused there.
    validate_configured_url(raw)
}

fn validate_with(
    raw: &str,
    resolve: bool,
    allow_local_network: bool,
) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(raw).map_err(|error| format!("not a URL: {error}"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(
            "URLs with embedded credentials are refused; send the token in a header".into(),
        );
    }
    let host = url
        .host_str()
        .ok_or_else(|| "the URL has no host".to_string())?
        .to_ascii_lowercase();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    // An IPv6 zone id (`fe80::1%25eth0`, `fe80::1%eth0`) names a local
    // interface, never a remote endpoint. Strip-or-parse games would classify
    // it by the address half and wave a link-local target through as if it
    // were ordinary, so a zoned literal is refused outright — before the
    // literal parse below ever sees it.
    if bare.contains('%') {
        return Err(
            "URLs with an IPv6 zone identifier are refused; name a routable address instead".into(),
        );
    }
    let literal: Option<IpAddr> = bare.parse().ok();
    let explicit_local = literal.is_some_and(|ip| ip.is_loopback())
        || host == "localhost"
        || host.ends_with(".localhost");

    match url.scheme() {
        "https" => {}
        "http" if explicit_local || allow_local_network => {}
        other => {
            return Err(format!(
                "scheme {other:?} is not allowed; use https, or a loopback host, or opt in to a local-network provider"
            ));
        }
    }

    if let Some(ip) = literal {
        if explicit_local || (allow_local_network && !is_metadata_or_unusable(ip)) {
            return Ok(url);
        }
        if is_disallowed(ip) {
            return Err(format!(
                "host {host} is a private, link-local, reserved or unspecified address; \
                 set provider.allow_local_network = true only for an endpoint you control"
            ));
        }
        return Ok(url);
    }

    if explicit_local {
        return Ok(url);
    }

    if resolve {
        let port = url.port_or_known_default().unwrap_or(443);
        let mut addrs = (host.as_str(), port)
            .to_socket_addrs()
            .map_err(|error| format!("cannot resolve {host}: {error}"))?;
        let first = addrs
            .next()
            .ok_or_else(|| format!("{host} resolved to no addresses"))?;
        for addr in std::iter::once(first).chain(addrs) {
            // A loopback answer to a *name* is always refused: only a literal
            // loopback address is an explicit local endpoint. Metadata and
            // other unusable ranges stay refused even with the local opt-in.
            if addr.ip().is_loopback()
                || is_metadata_or_unusable(addr.ip())
                || (!allow_local_network && is_disallowed(addr.ip()))
            {
                return Err(format!(
                    "{host} resolves to a private or loopback address; refusing the request"
                ));
            }
        }
    }

    Ok(url)
}

/// Ranges that are never an ordinary service endpoint, even for an opted-in
/// local provider: link-local metadata, broadcast, multicast and documentation.
fn is_metadata_or_unusable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.is_multicast()
                || ip.is_documentation()
        }
        IpAddr::V6(ip) => ip.is_unspecified() || ip.is_multicast() || ip.is_unicast_link_local(),
    }
}

/// Private, link-local, multicast, unspecified, broadcast and documentation
/// space. Loopback is deliberately **not** here: it is allowed when written
/// literally and refused when it is the answer to a domain lookup.
fn is_disallowed(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_private()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.is_multicast()
                || ip.is_documentation()
        }
        IpAddr::V6(ip) => {
            ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_guard_state_renders_one_exact_line() {
        assert_eq!(
            render_net_guard_state(true, "api.example.com"),
            "net_guard allow host=api.example.com"
        );
        assert_eq!(
            render_net_guard_state(false, "api.example.com"),
            "net_guard deny host=api.example.com"
        );
        assert_eq!(
            render_net_guard_state(true, ""),
            "net_guard allow host=none"
        );
        assert_eq!(
            render_net_guard_state(false, ""),
            "net_guard deny host=none"
        );
        assert_eq!(
            render_net_guard_state(true, "   "),
            "net_guard allow host=none"
        );
        assert_eq!(
            render_net_guard_state(false, "   "),
            "net_guard deny host=none"
        );
        assert_eq!(
            render_net_guard_state(false, "127.0.0.1"),
            "net_guard deny host=127.0.0.1"
        );
    }

    #[test]
    fn classify_hosts_splits_by_exact_case_sensitive_membership() {
        let hosts = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        let verdict = |a: &[&str], d: &[&str]| NetHostVerdict {
            allowed: hosts(a),
            denied: hosts(d),
        };
        let cases: &[(&str, Vec<String>, Vec<String>, NetHostVerdict)] = &[
            ("empty", hosts(&[]), hosts(&[]), verdict(&[], &[])),
            (
                "single exact allow",
                hosts(&["api.example.com"]),
                hosts(&["api.example.com"]),
                verdict(&["api.example.com"], &[]),
            ),
            (
                "mixed",
                hosts(&["api.example.com", "evil.example.com", "second.example.com"]),
                hosts(&["api.example.com", "second.example.com"]),
                verdict(
                    &["api.example.com", "second.example.com"],
                    &["evil.example.com"],
                ),
            ),
            (
                "case sensitive",
                hosts(&["API.example.com", "api.example.com", "Api.Example.com"]),
                hosts(&["api.example.com"]),
                verdict(
                    &["api.example.com"],
                    &["API.example.com", "Api.Example.com"],
                ),
            ),
            (
                "duplicates preserved",
                hosts(&["a.example", "a.example", "b.example", "a.example"]),
                hosts(&["a.example"]),
                verdict(&["a.example", "a.example", "a.example"], &["b.example"]),
            ),
            (
                "blank hosts always denied",
                hosts(&["", "   ", "api.example.com", " api.example.com"]),
                hosts(&["api.example.com", "", "   "]),
                verdict(&["api.example.com"], &["", "   ", " api.example.com"]),
            ),
            (
                "unicode exact and case sensitive",
                hosts(&[
                    "münchen.example",
                    "MÜNCHEN.example",
                    "例え.テスト",
                    "münchen.example",
                ]),
                hosts(&["münchen.example"]),
                verdict(
                    &["münchen.example", "münchen.example"],
                    &["MÜNCHEN.example", "例え.テスト"],
                ),
            ),
        ];
        for (name, input, allowlist, expected) in cases {
            assert_eq!(classify_hosts(input, allowlist), *expected, "{name}");
        }
    }

    #[test]
    fn public_https_and_explicit_local_endpoints_are_allowed() {
        for allowed in [
            "https://api.anthropic.com",
            "https://api.example.com/v1",
            "https://127.0.0.1:8788/mcp",
            "http://127.0.0.1:8788/mcp",
            "http://localhost:8788/mcp",
            "http://memnoth.localhost/mcp",
            "https://[::1]:8788",
        ] {
            assert!(
                validate_configured_url(allowed).is_ok(),
                "{allowed} should be allowed"
            );
        }
    }

    #[test]
    fn plain_http_to_a_remote_host_is_refused() {
        let error = validate_configured_url("http://api.example.com").unwrap_err();
        assert!(error.contains("https"), "{error}");
    }

    #[test]
    fn private_link_local_and_metadata_literals_are_refused() {
        for refused in [
            "https://10.0.0.1",
            "https://172.16.0.1",
            "https://192.168.1.1",
            "https://169.254.169.254/latest/meta-data",
            "https://0.0.0.0",
            "https://224.0.0.1",
            "https://198.51.100.10",
            "https://[fe80::1]",
            "https://[fc00::1]",
        ] {
            assert!(
                validate_configured_url(refused).is_err(),
                "{refused} should be refused"
            );
        }
    }

    #[test]
    fn a_local_network_provider_can_opt_in_but_metadata_stays_refused() {
        for allowed in [
            "http://192.168.1.10:11434/v1",
            "http://10.0.0.5:4000/v1",
            "http://router.home:4000/v1",
        ] {
            assert!(
                validate_provider_url(allowed, true).is_ok(),
                "{allowed} should be allowed with an explicit opt-in"
            );
            assert!(
                validate_provider_url(allowed, false).is_err(),
                "{allowed} must stay refused without the opt-in"
            );
        }
        // Opt-in widens the network, not the threat model: metadata endpoints
        // and loopback answers to a name remain refused.
        assert!(validate_provider_url("https://169.254.169.254/latest/meta-data", true).is_err());
        assert!(validate_provider_url("http://0.0.0.0:4000/v1", true).is_err());
        assert!(validate_provider_url("http://127.0.0.1:4000/v1", false).is_ok());
    }

    #[test]
    fn credentials_in_a_url_are_refused() {
        let error = validate_configured_url("https://user:secret@api.example.com").unwrap_err();
        assert!(error.contains("credentials"), "{error}");
    }

    #[test]
    fn zoned_ipv6_literals_are_refused_before_any_literal_parse() {
        for refused in [
            "https://[fe80::1%25eth0]/",
            "https://[fe80::1%eth0]/",
            "http://[::1%25lo]/",
        ] {
            let error = validate_configured_url(refused).unwrap_err();
            // Refused either by the explicit zone check in `validate_with`
            // or — on this `url` crate version — at parse time, which is an
            // even earlier refusal of the same literals.
            assert!(
                error.contains("zone identifier") || error.contains("not a URL"),
                "{refused}: {error}"
            );
            assert!(validate_provider_url(refused, true).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_cloud_base_is_https_or_loopback_without_credentials() {
        for allowed in [
            "https://memnoth.astrivya.ai",
            "https://plane.example/cloud",
            "http://127.0.0.1:8790",
            "http://localhost:8790",
            "https://[::1]:8790",
        ] {
            assert!(validate_cloud_base(allowed).is_ok(), "{allowed}");
        }
        for refused in [
            "http://plane.example",
            "http://192.168.1.10:8790",
            "https://192.168.1.10",
            "https://169.254.169.254",
            "https://user:secret@plane.example",
            "https://plane.example?next=/x",
            "https://plane.example#frag",
            "ftp://plane.example",
        ] {
            assert!(validate_cloud_base(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_domain_that_resolves_private_is_refused_before_a_request() {
        // `localhost` is handled as an explicit local host; a domain resolving
        // to loopback like this one must not be. This uses the OS resolver, so
        // it is the same path a request would take.
        let error = validate_before_request("https://localtest.me").unwrap_err();
        assert!(
            error.contains("private or loopback"),
            "expected a refusal naming the resolution, got: {error}"
        );
    }
}
