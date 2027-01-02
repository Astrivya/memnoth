//! `mn serve` — local HTTP API for editor integration.
//!
//! The endpoints answer questions about the person's vault and code graph, so
//! the server refuses to be a way for something else to read them:
//!
//! - every route except `/health` requires `Authorization: Bearer <token>`, and
//!   the token is a per-machine secret, not "whatever connected";
//! - every request's `Host` must name this machine, which is what stops a web
//!   page in a browser from reaching the server through DNS rebinding;
//! - a bind on anything but a loopback address requires an explicit token, so
//!   `--host 0.0.0.0` cannot quietly publish the vault to the network.
//! - `GET /` serves the static phone page without a token. The page
//!   holds no vault data; every data route still needs the bearer token, and
//!   `--phone` puts a fresh token for this run in the URL fragment.
//! - Every route is read-only unless `--allow-prompts` mounts the ones that
//!   send a prompt to the model, which gets read-only tools.

use axum::{
    Router,
    extract::{DefaultBodyLimit, Path, Query, Request, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Json, Response},
    routing::{get, post},
};
use memnoth_session::{Message, Role, Session};
use serde::Deserialize;
use serde_json::json;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tower_http::cors::{Any, CorsLayer};

use crate::context::AppContext;
use crate::kg;
use crate::output::{ErrorOutcome, ExitCode, Outcome, confirm};
use crate::provider::Exchange;
use crate::session::SessionStore;

/// Shared state for the HTTP server.
#[derive(Clone)]
struct ServerState {
    /// The context every handler reads, with `--graph-path` already applied, so
    /// the flag selects the graph the endpoints serve instead of being a
    /// plausible-looking argument nothing consulted.
    ctx: Arc<AppContext>,
    /// `--allow-prompts`: whether the prompt routes are mounted.
    prompts: bool,
    /// The one prompt this server is running, or the last one it finished.
    turn: Arc<Mutex<PhoneTurn>>,
}

/// What a request must present before a handler reads the vault.
#[derive(Clone)]
struct Guard {
    token: Arc<str>,
    /// The host this server was told to bind, used by the rebinding check.
    bound: String,
}

/// Where the token in force came from, so the banner can name it.
enum TokenSource {
    /// `--token`: the person supplied it.
    Flag,
    /// `MEMNOTH_SERVE_TOKEN`.
    Env,
    /// `~/.memnoth/serve.token`, read or written on first use.
    File(PathBuf),
    /// A fresh random token generated for a `--phone` run and never saved.
    Phone,
}

struct ServeToken {
    value: String,
    source: TokenSource,
}

/// Run `mn serve`.
pub async fn run(ctx: &AppContext, args: &crate::cli::ServeArgs) -> Result<Outcome, ErrorOutcome> {
    // Check flag combinations before looking for a network address: an
    // impossible `--phone` command must fail as a usage error, not because
    // this machine is offline.
    validate_serve_flags(args)?;
    if args.allow_prompts {
        refuse_incognito_prompts()?;
    }

    let graph_path = args
        .graph_path
        .clone()
        .map(PathBuf::from)
        .unwrap_or_else(|| ctx.graph_path.clone());

    // `--graph-path` is the answer to "which index do these endpoints read", so
    // it is applied to the context the handlers use.
    let mut served = ctx.clone();
    served.graph_path = graph_path;
    let state = ServerState {
        ctx: Arc::new(served),
        prompts: args.allow_prompts,
        turn: Arc::default(),
    };

    let lan_ip = if args.phone {
        Some(lan_address().ok_or_else(no_lan_address)?)
    } else {
        None
    };

    let token = choose_token(&ctx.home, args)?;

    let bind_host = lan_ip
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| args.host.clone().unwrap_or_else(|| "127.0.0.1".to_string()));

    // A token file is a per-machine secret for a loopback server. Binding it to
    // an address other machines can reach is a decision to publish the vault,
    // and that decision has to be made out loud with `--token` or the
    // environment, not inherited from a file created for local use.
    if !binds_privately(&bind_host) && matches!(token.source, TokenSource::File(_)) {
        return Err(ErrorOutcome::usage(format!(
            "refusing to bind {} without an explicit token",
            bind_host
        ))
        .with_cause(
            "the token file is a per-machine secret for a loopback server; publishing the vault \
             to the network needs a token chosen for that"
                .to_string(),
        )
        .with_fix("pass --token <secret> or set MEMNOTH_SERVE_TOKEN"));
    }

    let exposes_network = !binds_privately(&bind_host);
    if args.phone || (args.host.is_some() && exposes_network) {
        eprintln!();
        if args.phone {
            eprintln!("This starts a temporary Memnoth server on your local network.");
            eprintln!("  Address: http://{bind_host}:{}/", args.port);
            eprintln!("  Access:  requires a fresh token for this run");
            eprintln!("  Risk:    plain HTTP - use only on a trusted Wi-Fi network");
        } else {
            eprintln!("This binds the Memnoth server to an address other machines can reach.");
            eprintln!("  Host:    {bind_host}");
            eprintln!("  Access:  requires the configured bearer token");
            eprintln!(
                "  Risk:    plain HTTP unless a TLS proxy is in front - publish only on a trusted network"
            );
        }
        if args.allow_prompts {
            eprintln!(
                "  Prompts: enabled - anyone with the token can send prompts to your model and read your vault and code graph"
            );
        } else {
            eprintln!("  Prompts: disabled (read-only vault and code graph)");
        }
        let question = if args.phone {
            "Start local phone server?"
        } else {
            "Bind the server to this network address?"
        };
        if !confirm(question, args.yes)? {
            return Ok(Outcome::new(
                "serve",
                "Cancelled; the server was not started.",
                json!({ "served": false, "cancelled": true }),
            ));
        }
    }

    let guard = Guard {
        token: Arc::from(token.value.as_str()),
        bound: bind_host.clone(),
    };

    let mut protected = Router::new()
        .route("/kg/status", get(kg_status))
        .route("/kg/search", get(kg_search))
        .route("/kg/impact/{symbol}", get(kg_impact))
        .route("/kg/explore/{symbol}", get(kg_explore))
        .route("/kg/refs/{symbol}", get(kg_refs))
        .route("/kg/callers/{symbol}", get(kg_callers))
        .route("/kg/callees/{symbol}", get(kg_callees))
        .route("/kg/def/{symbol}", get(kg_def))
        .route("/vault/asof", get(vault_asof))
        .route("/vault/recall", get(vault_recall))
        .route("/vault/history/{name}", get(vault_history))
        .route("/session/current", get(session_current))
        .route("/session/list", get(session_list))
        .route("/session/messages/{name}", get(session_messages))
        .route("/phone/status", get(phone_status));
    // Not mounted without the flag, so the default server has no route that
    // spends model credits or writes a session.
    if args.allow_prompts {
        protected = protected
            .route("/phone/messages", post(phone_message))
            .route("/phone/turn/{id}", get(phone_turn));
    }
    protected = protected
        .layer(DefaultBodyLimit::max(MAX_PROMPT_BODY))
        .route_layer(middleware::from_fn_with_state(guard, authorize))
        .layer(middleware::from_fn(json_rejections));

    // CORS is not the boundary — the bearer token is — so an open origin list
    // only decides which pages may *send* a token the caller already has.
    if args.cors {
        protected = protected.layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        );
    }

    // `/` and `/health` stay open: a phone needs the static page, a supervisor
    // needs to know the process is up, and neither says anything about the
    // vault. Every data route remains behind the bearer token.
    let app = Router::new()
        .route("/", get(phone_page))
        .route("/health", get(health))
        .merge(protected)
        .with_state(state);

    let addr: SocketAddr =
        format!("{}:{}", bind_host, args.port)
            .parse()
            .map_err(|e: std::net::AddrParseError| {
                ErrorOutcome::new(ExitCode::Usage, "invalid host or port")
                    .with_cause(e.to_string())
                    .with_fix("use --host 127.0.0.1 --port 3030")
            })?;

    let listener = TcpListener::bind(addr).await.map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, format!("cannot bind to {addr}"))
            .with_cause(e.to_string())
            .with_fix("pick another port with --port")
    })?;

    // The address that is actually listening, not the one that was asked for.
    // `--port 0` asks the OS to choose, and a banner printing `:0` names a server
    // nobody can reach — the same shape of lie as a port that never bound.
    let addr = listener.local_addr().unwrap_or(addr);

    if !args.json {
        eprintln!("Server listening on http://{}", addr);
        match &token.source {
            TokenSource::Flag => eprintln!("Auth:      --token"),
            TokenSource::Env => eprintln!("Auth:      MEMNOTH_SERVE_TOKEN"),
            TokenSource::File(path) => {
                eprintln!("Auth:      Authorization: Bearer $(cat {})", path.display())
            }
            TokenSource::Phone => {
                eprintln!("Auth:      fresh token for this run (not saved)")
            }
        }
        if args.cors {
            eprintln!("CORS:      any origin (the bearer token is still required)");
        }
        if args.allow_prompts {
            eprintln!(
                "Prompts:   allowed — anyone with the token can use your model and read the vault and code graph"
            );
        }
        if args.phone {
            let phone_url = format!("http://{}/#token={}", addr, token.value);
            for line in phone_info_lines(&addr, &token.value) {
                eprintln!("{line}");
            }
            match qr::render_terminal(&phone_url) {
                Ok(lines) => {
                    eprintln!("Scan this QR code with your phone:");
                    for line in lines {
                        eprintln!("{line}");
                    }
                }
                Err(error) => eprintln!("QR:        {error}"),
            }
        }
        eprintln!("Endpoints:");
        eprintln!("  GET  /                       - Phone page (static, no data)");
        eprintln!("  GET  /health                 - Health check");
        eprintln!("  GET  /kg/status              - Code graph status");
        eprintln!("  GET  /kg/search?q=...        - Search symbols");
        eprintln!("  GET  /kg/impact/{{symbol}}    - Symbol impact");
        eprintln!("  GET  /kg/explore/{{symbol}}   - Explore symbol");
        eprintln!("  GET  /kg/refs/{{symbol}}      - References to symbol");
        eprintln!("  GET  /kg/callers/{{symbol}}   - Callers of symbol");
        eprintln!("  GET  /kg/callees/{{symbol}}   - Callees of symbol");
        eprintln!("  GET  /kg/def/{{symbol}}       - Definition of symbol");
        eprintln!("  GET  /vault/asof?at=...      - Vault at timestamp");
        eprintln!("  GET  /vault/recall?q=...     - Recall vault facts");
        eprintln!("  GET  /vault/history/{{name}}  - Vault history");
        eprintln!("  GET  /session/current        - Most recent session (serve attaches none)");
        eprintln!("  GET  /session/list           - List sessions");
        eprintln!("  GET  /session/messages/{{name}} - Read one conversation");
        eprintln!("  GET  /phone/status           - Whether prompts are allowed");
        if args.allow_prompts {
            eprintln!("  POST /phone/messages         - Send a prompt to the model");
            eprintln!("  GET  /phone/turn/{{id}}        - Whether that prompt has finished");
        }
    }

    axum::serve(listener, app).await.map_err(|e| {
        ErrorOutcome::new(ExitCode::Unexpected, "the API server failed").with_cause(e.to_string())
    })?;

    let data = json!({
        "served": true,
        "address": addr.to_string(),
    });

    Ok(Outcome::new(
        "serve",
        format!("Server stopped (was listening on {})", addr),
        data,
    ))
}

/// Health check endpoint.
///
/// No paths: a health probe is for a supervisor, and the graph location is an
/// answer about this machine that an unauthenticated request has not earned.
async fn health() -> impl IntoResponse {
    Json(json!({ "status": "ok" }))
}

/// The phone page.
///
/// The page is static and carries no user data or token. A strict CSP with
/// hashes for its one inline script and style block permits only same-origin
/// data fetches, so an injected string cannot call another origin.
async fn phone_page() -> impl IntoResponse {
    let mut headers = HeaderMap::new();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(value) = HeaderValue::from_str(&page_csp()) {
        headers.insert(header::CONTENT_SECURITY_POLICY, value);
    }
    (headers, Html(page_html()))
}

/// Find the IPv4 LAN address a phone on the same Wi-Fi can reach.
///
/// A UDP `connect` sends no packet; it only asks the OS which local address it
/// would use to reach the target. The route probe picks the default outbound
/// interface (normally Wi-Fi), with a few private gateways as fallback for a
/// LAN that has no internet default route.
fn lan_address() -> Option<IpAddr> {
    let probes = [
        "8.8.8.8:80",
        "1.1.1.1:80",
        "192.168.0.1:80",
        "192.168.1.1:80",
        "10.0.0.1:80",
        "172.16.0.1:80",
    ];
    for probe in probes {
        let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else {
            continue;
        };
        if socket.connect(probe).is_err() {
            continue;
        }
        if let Ok(local) = socket.local_addr() {
            let ip = local.ip();
            if ip.is_ipv4() && !ip.is_loopback() && !ip.is_unspecified() {
                return Some(ip);
            }
        }
    }
    None
}

/// The conflict between `--phone` and an explicit `--host` or `--token`, if
/// there is one. Both surfaces (clap CLI and the TUI slash parser) use this so
/// an impossible combination is a usage error instead of being ignored.
pub(crate) fn phone_conflict(
    phone: bool,
    host: Option<&str>,
    token: Option<&str>,
) -> Option<String> {
    if !phone {
        return None;
    }
    if token.is_some() {
        return Some(
            "--phone cannot be combined with --token; --phone creates a fresh token for this run"
                .to_string(),
        );
    }
    if host.is_some() {
        return Some(
            "--phone cannot be combined with --host; --phone binds this machine's LAN address"
                .to_string(),
        );
    }
    None
}

/// Refuse flag combinations that would otherwise be silently ignored.
fn validate_serve_flags(args: &crate::cli::ServeArgs) -> Result<(), ErrorOutcome> {
    let Some(message) = phone_conflict(args.phone, args.host.as_deref(), args.token.as_deref())
    else {
        return Ok(());
    };
    Err(ErrorOutcome::usage(message)
        .with_fix("use --phone alone, or use --host <ADDR> with --token <SECRET>"))
}

/// The token in force: `--phone` always gets a fresh one for this run, and
/// never reads or writes the saved token file; otherwise flag, environment, or
/// the machine's token file.
fn choose_token(
    home: &std::path::Path,
    args: &crate::cli::ServeArgs,
) -> Result<ServeToken, ErrorOutcome> {
    if args.phone {
        return Ok(ServeToken {
            value: random_token(),
            source: TokenSource::Phone,
        });
    }
    resolve_token(home, args.token.as_deref())
}

/// Banner lines for a `--phone` run: the URL with the token in the fragment,
/// the plain-HTTP warning, and the VPN warning.
fn phone_info_lines(addr: &SocketAddr, token: &str) -> Vec<String> {
    vec![
        format!("Phone URL: http://{addr}/#token={token}"),
        "Security:  plain HTTP — no encryption; use only on a trusted Wi-Fi network.".to_string(),
        "Network:   a VPN can make the printed address wrong; turn off the VPN if the phone cannot connect.".to_string(),
    ]
}

/// Clear refusal when `--phone` cannot find a Wi-Fi/LAN address to bind.
fn no_lan_address() -> ErrorOutcome {
    ErrorOutcome::new(ExitCode::Unexpected, "no LAN address found for --phone")
        .with_cause(
            "this machine is not on a Wi-Fi or LAN network, so a phone cannot reach it".to_string(),
        )
        .with_fix("connect to Wi-Fi, or pass --host <LAN-IP> with --token <secret>")
}

/// Create a fresh high-entropy token for one serve run.
fn random_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// The page's inline CSS. Kept separate so the CSP hash covers exactly this
/// text and nothing else.
const PHONE_CSS: &str = r#"
:root{color-scheme:light dark;--bg:#f7f5f0;--card:#fff;--ink:#1d1b16;--soft:#5f5a50;--line:#ddd6c8;--accent:#1d6b4f;--error:#a4312a}
@media (prefers-color-scheme:dark){:root{--bg:#151713;--card:#20231d;--ink:#eceee7;--soft:#a8ad9f;--line:#3a3f35;--accent:#6bc49a;--error:#ef8b82}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--ink);font:16px/1.5 ui-sans-serif,system-ui,-apple-system,"Segoe UI",sans-serif}
main{max-width:720px;margin:0 auto;padding:20px 16px 48px}
header{border-bottom:1px solid var(--line);padding-bottom:14px;margin-bottom:16px}
h1{margin:0;font-size:24px;letter-spacing:-.02em}
.lede{margin:4px 0 0;color:var(--soft);font-size:14px}
.status{min-height:1.5em;margin:10px 0;padding:8px 10px;border:1px solid var(--line);border-radius:8px;background:var(--card);color:var(--soft);font-size:14px;overflow-wrap:anywhere}
.status.error{border-color:var(--error);color:var(--error)}
section{margin:22px 0}
.section-head{display:flex;align-items:center;justify-content:space-between;gap:12px}
h2{margin:0 0 10px;font-size:14px;text-transform:uppercase;letter-spacing:.07em;color:var(--soft)}
form{display:flex;gap:8px;margin-bottom:12px}
input[type=search]{flex:1;min-width:0;padding:11px 12px;border:1px solid var(--line);border-radius:9px;background:var(--card);color:var(--ink);font:inherit}
button{font:inherit;padding:10px 14px;border:1px solid var(--line);border-radius:9px;background:var(--card);color:var(--ink);cursor:pointer}
button:disabled,textarea:disabled{opacity:.55;cursor:default}
button:hover,button:focus-visible{border-color:var(--accent);outline:none}
button[type=submit]{background:var(--accent);border-color:var(--accent);color:#fff}
.card{padding:12px 14px;margin:10px 0;border:1px solid var(--line);border-radius:10px;background:var(--card)}
.item-title{margin:0 0 4px;font-size:16px;overflow-wrap:anywhere}
.meta{margin:2px 0;color:var(--soft);font-size:13px;overflow-wrap:anywhere}
.summary{margin:6px 0 0;font-size:14px;white-space:pre-wrap;overflow-wrap:anywhere}
.reason{margin:6px 0 0;font-size:13px;color:var(--soft)}
.link-button{margin-top:8px;padding:7px 11px;font-size:14px}
.chain{margin:8px 0 0;padding-left:18px}
.chain li{margin:6px 0}
.fact{display:block;font-size:14px;white-space:pre-wrap;overflow-wrap:anywhere}
[hidden]{display:none!important}
#chat-form{align-items:flex-end}
textarea{flex:1;min-width:0;min-height:48px;padding:11px 12px;border:1px solid var(--line);border-radius:9px;background:var(--card);color:var(--ink);font:inherit;resize:vertical}
.message{padding:8px 12px;margin:8px 0;border-left:3px solid var(--line)}
.message.assistant{border-left-color:var(--accent)}
.empty{margin:6px 0;color:var(--soft);font-size:14px}
.sr-only{position:absolute;width:1px;height:1px;padding:0;margin:-1px;overflow:hidden;clip:rect(0,0,0,0);white-space:nowrap;border:0}
"#;

/// The page's inline script. It reads the token from the URL fragment (which
/// always wins over the saved copy in sessionStorage), removes the fragment
/// from the address bar, sends the token as a bearer header, and renders every
/// value with `textContent` — never HTML markup.
const PHONE_JS: &str = r##"
(function () {
  "use strict";
  var TOKEN_KEY = "memnoth.serve.token";
  var token = readToken();
  var statusEl = document.getElementById("status");
  var sessionsEl = document.getElementById("sessions");
  var resultsEl = document.getElementById("results");
  var historyTitle = document.getElementById("history-title");
  var historyEl = document.getElementById("history");
  var queryInput = document.getElementById("query");
  var searchButton = document.getElementById("search-submit");
  var refreshButton = document.getElementById("refresh-sessions");
  var newChatButton = document.getElementById("new-chat");
  var chatSection = document.getElementById("chat-section");
  var chatTitle = document.getElementById("chat-title");
  var chatNote = document.getElementById("chat-note");
  var chatEl = document.getElementById("chat");
  var chatForm = document.getElementById("chat-form");
  var chatInput = document.getElementById("chat-input");
  var chatSend = document.getElementById("chat-send");
  var promptsAllowed = false;
  var chatName = null;
  // Bumped whenever the chat panel changes, so a slow reply cannot replace
  // the chat that was opened after it.
  var chatView = 0;

  function readStoredToken() {
    try { return window.sessionStorage.getItem(TOKEN_KEY); } catch (error) { return null; }
  }

  function storeToken(value) {
    try { window.sessionStorage.setItem(TOKEN_KEY, value); } catch (error) {}
  }

  function clearStoredToken() {
    try { window.sessionStorage.removeItem(TOKEN_KEY); } catch (error) {}
  }

  function readToken() {
    var hash = window.location.hash || "";
    var value = null;
    if (hash.charAt(0) === "#") {
      value = new URLSearchParams(hash.slice(1)).get("token");
    }
    if (value && value.trim()) {
      value = value.trim();
      storeToken(value);
    } else {
      value = readStoredToken();
    }
    if (hash || window.location.search) {
      window.history.replaceState(null, "", window.location.pathname);
    }
    return value && value.trim() ? value.trim() : null;
  }

  function forgetToken() {
    token = null;
    clearStoredToken();
    queryInput.disabled = true;
    searchButton.disabled = true;
    refreshButton.disabled = true;
    newChatButton.disabled = true;
    setSending(true);
    showStatus("The server rejected the token. Clear the old URL and scan the QR code again from mn serve --phone.", true);
  }

  function el(tag, className, text) {
    var node = document.createElement(tag);
    if (className) { node.className = className; }
    if (text !== undefined && text !== null) { node.textContent = String(text); }
    return node;
  }

  function clear(node) {
    while (node.firstChild) { node.removeChild(node.firstChild); }
  }

  function showStatus(message, isError) {
    statusEl.textContent = message;
    statusEl.className = isError ? "status error" : "status";
  }

  function clearStatus() {
    statusEl.textContent = "";
    statusEl.className = "status";
  }

  function fmtTime(ms) {
    if (!ms) { return ""; }
    var date = new Date(Number(ms));
    return isNaN(date.getTime()) ? String(ms) : date.toLocaleString();
  }

  function api(path, body) {
    var options = {
      cache: "no-store",
      headers: { "Authorization": "Bearer " + token }
    };
    if (body) {
      options.method = "POST";
      options.headers["Content-Type"] = "application/json";
      options.body = JSON.stringify(body);
    }
    return fetch(path, options).then(function (response) {
      if (response.status === 401) {
        forgetToken();
        var expired = new Error("unauthorized");
        expired.tokenRejected = true;
        throw expired;
      }
      return response.json().catch(function () { return {}; }).then(function (body) {
        if (!response.ok || !body || body.ok !== true) {
          throw new Error((body && body.error) || ("HTTP " + response.status));
        }
        return body.data;
      });
    });
  }

  function reportFailure(prefix, error) {
    if (error && error.tokenRejected) { return; }
    showStatus(prefix + error.message, true);
  }

  function loadSessions() {
    api("/session/list").then(function (data) {
      clearStatus();
      clear(sessionsEl);
      var sessions = (data && data.sessions) || [];
      if (!sessions.length) {
        sessionsEl.appendChild(el("p", "empty", "No sessions yet."));
        return;
      }
      sessions.forEach(function (session) {
        var card = el("article", "card");
        card.appendChild(el("h3", "item-title", session.name || "(unnamed)"));
        var meta = [];
        if (session.model) { meta.push(session.model); }
        if (session.messages !== undefined && session.messages !== null) { meta.push(session.messages + " messages"); }
        if (session.created_ms) { meta.push(fmtTime(session.created_ms)); }
        if (meta.length) { card.appendChild(el("p", "meta", meta.join(" · "))); }
        if (session.title) { card.appendChild(el("p", "summary", session.title)); }
        var open = el("button", "link-button", "Open chat");
        open.type = "button";
        open.setAttribute("aria-label", "Open chat " + (session.name || ""));
        open.addEventListener("click", function () { openChat(session.name || ""); });
        card.appendChild(open);
        sessionsEl.appendChild(card);
      });
    }).catch(function (error) {
      reportFailure("Sessions failed: ", error);
    });
  }

  function setSending(sending) {
    chatInput.disabled = sending;
    chatSend.disabled = sending;
  }

  function showChat(name, title) {
    chatView += 1;
    chatName = name;
    chatTitle.textContent = title;
    chatNote.textContent = "";
    clear(chatEl);
    chatForm.hidden = !promptsAllowed;
    chatSection.hidden = false;
    chatSection.scrollIntoView();
    return chatView;
  }

  function openChat(name) {
    var view = showChat(name, name);
    chatEl.appendChild(el("p", "empty", "Loading…"));
    return api("/session/messages/" + encodeURIComponent(name)).then(function (data) {
      if (view !== chatView) { return; }
      clear(chatEl);
      var notes = [];
      if (data.damaged) { notes.push("Part of this chat's file is damaged; this is what could be recovered."); }
      if (data.hidden) { notes.push(data.hidden + " tool or system message(s) not shown."); }
      if (promptsAllowed && (!data.phone_chat || data.damaged)) { notes.push("Sending continues in a new copy, so the laptop's chat is not changed."); }
      chatNote.textContent = notes.join(" ");
      if (!data.messages.length) { chatEl.appendChild(el("p", "empty", "No messages.")); }
      data.messages.forEach(function (message) {
        var row = el("div", "message " + (message.role === "assistant" ? "assistant" : "user"));
        row.appendChild(el("p", "meta", (message.role === "assistant" ? "memnoth" : "You") + " · " + fmtTime(message.at_ms)));
        row.appendChild(el("p", "summary", message.content));
        chatEl.appendChild(row);
      });
      if (chatEl.lastChild) { chatEl.lastChild.scrollIntoView({ block: "nearest" }); }
    }).catch(function (error) {
      if (view !== chatView) { return; }
      clear(chatEl);
      chatEl.appendChild(el("p", "empty", "Could not open this chat: " + error.message));
    });
  }

  function wait(ms) {
    return new Promise(function (resolve) { window.setTimeout(resolve, ms); });
  }

  // A phone that sleeps or changes network drops a request or two; the laptop
  // is still answering, so only give up after several failures in a row.
  function waitForTurn(id, failures) {
    return wait(1000).then(function () {
      return api("/phone/turn/" + id);
    }).then(function (turn) {
      if (turn.running) { return waitForTurn(id, 0); }
      if (turn.error) { throw new Error(turn.error); }
      return turn.chat;
    }, function (error) {
      if (error.tokenRejected || failures >= 10) { throw error; }
      return waitForTurn(id, failures + 1);
    });
  }

  function sendMessage(event) {
    event.preventDefault();
    var text = chatInput.value.trim();
    if (!text) { return; }
    var view = chatView;
    setSending(true);
    showStatus("Waiting for the answer…", false);
    api("/phone/messages", { chat: chatName, content: text }).then(function (data) {
      return waitForTurn(data.turn, 0);
    }).then(function (name) {
      setSending(false);
      chatInput.value = "";
      showStatus("Answer saved in " + name + ".", false);
      loadSessions();
      if (view === chatView) { return openChat(name); }
    }).catch(function (error) {
      if (error.tokenRejected) { return; }
      setSending(false);
      reportFailure("Message failed: ", error);
    });
  }

  function renderHits(hits) {
    clear(resultsEl);
    if (!hits.length) {
      resultsEl.appendChild(el("p", "empty", "No matching memories."));
      return;
    }
    hits.forEach(function (hit) {
      var card = el("article", "card");
      card.appendChild(el("h3", "item-title", hit.name || "(unnamed)"));
      var meta = [];
      if (hit.kind) { meta.push(hit.kind); }
      if (typeof hit.score === "number") { meta.push("score " + hit.score.toFixed(3)); }
      if (meta.length) { card.appendChild(el("p", "meta", meta.join(" · "))); }
      if (hit.summary) { card.appendChild(el("p", "summary", hit.summary)); }
      var button = el("button", "link-button", "Show history");
      button.type = "button";
      button.addEventListener("click", function () { loadHistory(hit.name || ""); });
      card.appendChild(button);
      resultsEl.appendChild(card);
    });
  }

  function runSearch(event) {
    if (event) { event.preventDefault(); }
    var query = queryInput.value.trim();
    clear(resultsEl);
    if (!query) {
      showStatus("Type a word to search memory.", false);
      return;
    }
    showStatus("Searching…", false);
    api("/vault/recall?q=" + encodeURIComponent(query) + "&limit=20").then(function (data) {
      var hits = (data && data.hits) || [];
      showStatus(hits.length + " result(s) for \"" + query + "\"", false);
      renderHits(hits);
    }).catch(function (error) {
      reportFailure("Search failed: ", error);
    });
  }

  function renderHistory(data) {
    clear(historyEl);
    var versions = (data && data.versions) || [];
    if (!versions.length) {
      historyEl.appendChild(el("p", "empty", "No history for that name."));
      return;
    }
    versions.forEach(function (version, index) {
      var card = el("article", "card");
      var label = "Version " + (index + 1);
      if (version.entity_id !== undefined && version.entity_id !== null) { label += " (#" + version.entity_id + ")"; }
      card.appendChild(el("h3", "item-title", label));
      var meta = [fmtTime(version.valid_from) + " → " + (version.valid_to ? fmtTime(version.valid_to) : "now")];
      if (version.via) { meta.push("via " + version.via); }
      card.appendChild(el("p", "meta", meta.join(" · ")));
      if (version.change_reason) { card.appendChild(el("p", "reason", "Reason: " + version.change_reason)); }
      var summary = version.summary || (version.snapshot && version.snapshot.summary);
      if (summary) { card.appendChild(el("p", "summary", summary)); }
      var chain = Array.isArray(version.chain) ? version.chain : [];
      if (chain.length) {
        var list = el("ul", "chain");
        chain.forEach(function (fact) {
          var item = el("li");
          item.appendChild(el("span", "fact", fact.fact || ""));
          var bits = [];
          if (fact.author) { bits.push("by " + fact.author); }
          if (fact.date) { bits.push(fmtTime(fact.date)); }
          if (fact.source) { bits.push("source " + fact.source); }
          if (bits.length) { item.appendChild(el("span", "meta", bits.join(" · "))); }
          list.appendChild(item);
        });
        card.appendChild(list);
      }
      historyEl.appendChild(card);
    });
  }

  function loadHistory(name) {
    if (!name) { return; }
    historyTitle.textContent = "History of " + name;
    clear(historyEl);
    showStatus("Loading history…", false);
    api("/vault/history/" + encodeURIComponent(name)).then(function (data) {
      showStatus("Loaded history.", false);
      renderHistory(data);
    }).catch(function (error) {
      reportFailure("History failed: ", error);
    });
  }

  if (!token) {
    queryInput.disabled = true;
    searchButton.disabled = true;
    refreshButton.disabled = true;
    newChatButton.disabled = true;
    showStatus("No token in the address or this session. Scan the QR code from mn serve --phone.", false);
    return;
  }

  document.getElementById("search-form").addEventListener("submit", runSearch);
  refreshButton.addEventListener("click", loadSessions);
  newChatButton.addEventListener("click", function () { showChat(null, "New chat"); chatInput.focus(); });
  document.getElementById("chat-close").addEventListener("click", function () {
    chatView += 1;
    chatSection.hidden = true;
  });
  chatForm.addEventListener("submit", sendMessage);
  api("/phone/status").then(function (data) {
    promptsAllowed = data.prompts === true;
    newChatButton.hidden = !promptsAllowed;
    chatForm.hidden = !promptsAllowed;
    document.getElementById("mode").textContent = promptsAllowed
      ? "You can send messages. The model can read memory and the code graph, not change files."
      : "Read-only. Start mn serve with --allow-prompts to send messages.";
  }).catch(function (error) { reportFailure("Status failed: ", error); });
  loadSessions();
})();
"##;

/// The complete static page. No token, vault, session or graph value is ever
/// interpolated here.
fn page_html() -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>memnoth · phone</title>
<style>{css}</style>
</head>
<body>
<main>
  <header>
    <h1>memnoth</h1>
    <p class="lede">Your laptop's memnoth. Plain HTTP — trusted Wi-Fi only.</p>
    <p id="mode" class="lede"></p>
  </header>
  <p id="status" class="status" role="status" aria-live="polite"></p>
  <section id="chat-section" aria-labelledby="chat-title" hidden>
    <div class="section-head"><h2 id="chat-title">Chat</h2><button id="chat-close" type="button">Close</button></div>
    <p id="chat-note" class="meta"></p>
    <div id="chat"></div>
    <form id="chat-form" autocomplete="off" hidden>
      <label class="sr-only" for="chat-input">Message</label>
      <textarea id="chat-input" rows="2" maxlength="8000" placeholder="Ask memnoth…" required></textarea>
      <button id="chat-send" type="submit">Send</button>
    </form>
  </section>
  <section aria-labelledby="sessions-heading">
    <div class="section-head"><h2 id="sessions-heading">Sessions</h2><button id="new-chat" type="button" hidden>New chat</button><button id="refresh-sessions" type="button">Refresh</button></div>
    <div id="sessions"></div>
  </section>
  <section aria-labelledby="search-heading">
    <h2 id="search-heading">Memory search</h2>
    <form id="search-form" autocomplete="off">
      <label class="sr-only" for="query">Search memory</label>
      <input id="query" name="q" type="search" placeholder="Search beliefs…" required>
      <button id="search-submit" type="submit">Search</button>
    </form>
    <div id="results"></div>
  </section>
  <section aria-labelledby="history-title">
    <h2 id="history-title">Belief history</h2>
    <div id="history"></div>
  </section>
</main>
<script>{js}</script>
</body>
</html>"#,
        css = PHONE_CSS,
        js = PHONE_JS
    )
}

/// Strict CSP for the page: no external origins, no framing, and only the two
/// exact inline blocks (by SHA-256 hash) plus same-origin data fetches.
fn page_csp() -> String {
    format!(
        "default-src 'none'; script-src 'sha256-{}'; style-src 'sha256-{}'; \
         connect-src 'self'; img-src 'none'; font-src 'none'; object-src 'none'; \
         base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        csp_hash(PHONE_JS),
        csp_hash(PHONE_CSS)
    )
}

fn csp_hash(source: &str) -> String {
    use sha2::{Digest, Sha256};
    base64_encode(&Sha256::digest(source.as_bytes()))
}

/// Small standard base64 encoder for CSP hashes (no extra dependency).
fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(first >> 2) as usize] as char);
        out.push(TABLE[(((first & 0x03) << 4) | (second >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((second & 0x0f) << 2) | (third >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(third & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// The one place a request is allowed to read the vault.
async fn authorize(State(guard): State<Guard>, request: Request, next: Next) -> Response {
    if !host_allowed(request.headers(), &guard.bound) {
        return reject(
            StatusCode::FORBIDDEN,
            "host not allowed: this server answers only to a name for this machine",
        );
    }
    if !token_matches(bearer(request.headers()), &guard.token) {
        return reject(
            StatusCode::UNAUTHORIZED,
            "unauthorized: send Authorization: Bearer <token>",
        );
    }
    next.run(request).await
}

fn reject(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "ok": false, "error": message }))).into_response()
}

/// Convert axum's extractor rejections (missing/invalid query fields, bad path
/// parameters, malformed JSON) from plain text into the API's JSON envelope.
async fn json_rejections(request: Request, next: Next) -> Response {
    let response = next.run(request).await;
    if response.status() != StatusCode::BAD_REQUEST {
        return response;
    }
    let is_plain_text = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/plain"));
    if !is_plain_text {
        return response;
    }
    let (_parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 64 * 1024)
        .await
        .unwrap_or_default();
    let message = String::from_utf8_lossy(&bytes).trim().to_string();
    let message = if message.is_empty() {
        "bad request".to_string()
    } else {
        message
    };
    reject(StatusCode::BAD_REQUEST, &message)
}

/// Map an input-validation error message onto 400 and leave infrastructure
/// faults as 500.
fn tool_error(message: String) -> Response {
    let trimmed = message.trim();
    let status = if trimmed.starts_with("invalid --") || trimmed == "the search query is empty" {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    api_error(status, message)
}

/// The bearer token a request carries, if any.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, rest) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = rest.trim();
    (!token.is_empty()).then_some(token)
}

/// Constant-time comparison: a token check that leaks its progress through
/// timing is an oracle, and this one guards the vault.
fn token_matches(provided: Option<&str>, expected: &str) -> bool {
    let Some(provided) = provided else {
        return false;
    };
    let (a, b) = (provided.as_bytes(), expected.as_bytes());
    let mut diff = (a.len() ^ b.len()) as u8;
    for index in 0..a.len().max(b.len()) {
        let left = a.get(index).copied().unwrap_or(0);
        let right = b.get(index).copied().unwrap_or(0);
        diff |= left ^ right;
    }
    diff == 0
}

/// Whether a request's `Host` names this machine.
///
/// DNS rebinding works by pointing an attacker-controlled name at 127.0.0.1:
/// the browser sends the request, and the name in `Host` is the attacker's. A
/// loopback server that insists on a loopback name is not reachable that way.
fn host_allowed(headers: &HeaderMap, bound: &str) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        // HTTP/1.0 may omit Host; a rebinding attack cannot, so refusing costs
        // nothing and closes the path that would otherwise be open.
        return false;
    };
    let name = host_name(host);
    if is_loopback_name(&name) || name.eq_ignore_ascii_case(bound) {
        return true;
    }
    // A bind on a wildcard address is an explicit decision to accept other
    // machines, and then their name for this host is whatever they call it.
    !binds_privately(bound)
}

/// `example.com:3030` → `example.com`; `[::1]:3030` → `::1`.
fn host_name(host: &str) -> String {
    let trimmed = host.trim();
    let without_port = if let Some(rest) = trimmed.strip_prefix('[') {
        match rest.split_once(']') {
            Some((inner, _)) => inner,
            None => rest,
        }
    } else {
        match trimmed.rsplit_once(':') {
            // Only strip when what follows is a port, not the colons of a bare IPv6.
            Some((head, tail)) if tail.chars().all(|c| c.is_ascii_digit()) => head,
            _ => trimmed,
        }
    };
    without_port.to_ascii_lowercase()
}

fn is_loopback_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("localhost")
        || name == "::1"
        || name == "0:0:0:0:0:0:0:1"
        || name
            .strip_prefix("127.")
            .is_some_and(|rest| rest.split('.').all(|part| part.parse::<u8>().is_ok()))
}

/// Whether a bind address is reachable by this machine only.
fn binds_privately(host: &str) -> bool {
    is_loopback_name(&host_name(host))
}

/// One-line, machine-readable status for a `serve` instance.
///
/// `bool`'s `Display` is lowercase, so the bound field is a stable token a
/// caller can compare without folding case. The line carries no paths or token,
/// only whether the listener bound and which port it reports.
pub fn render_serve_status(bound: bool, port: u16) -> String {
    format!("serve bound={bound} port={port}")
}

/// The token in force: flag, then environment, then the machine's token file.
fn resolve_token(
    home: &std::path::Path,
    requested: Option<&str>,
) -> Result<ServeToken, ErrorOutcome> {
    if let Some(token) = requested {
        let token = token.trim();
        if token.is_empty() {
            return Err(ErrorOutcome::usage("--token cannot be empty"));
        }
        return Ok(ServeToken {
            value: token.to_string(),
            source: TokenSource::Flag,
        });
    }
    if let Ok(token) = std::env::var("MEMNOTH_SERVE_TOKEN") {
        let token = token.trim().to_string();
        if token.is_empty() {
            return Err(ErrorOutcome::usage("MEMNOTH_SERVE_TOKEN cannot be empty"));
        }
        return Ok(ServeToken {
            value: token,
            source: TokenSource::Env,
        });
    }

    let path = home.join("serve.token");
    match std::fs::read_to_string(&path) {
        Ok(existing) if !existing.trim().is_empty() => Ok(ServeToken {
            value: existing.trim().to_string(),
            source: TokenSource::File(path),
        }),
        // A missing file and an unreadable one are the same situation: there is
        // no token to use, so one is created rather than the server running
        // without the check.
        Ok(_) | Err(_) => {
            // 64 hex digits from two v4 UUIDs: 244 bits of randomness, and one
            // fewer dependency than pulling in an RNG for a local secret.
            let token = random_token();
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|error| {
                    ErrorOutcome::new(ExitCode::Unexpected, "cannot create the state directory")
                        .with_cause(format!("{}: {error}", parent.display()))
                })?;
            }
            write_token_file(&path, &token).map_err(|error| {
                ErrorOutcome::new(ExitCode::Unexpected, "cannot write the serve token")
                    .with_cause(format!("{}: {error}", path.display()))
            })?;
            Ok(ServeToken {
                value: token,
                source: TokenSource::File(path),
            })
        }
    }
}

/// Create the token file private to this user.
///
/// The mode is set on `open`, not with a `chmod` afterwards: between a plain
/// write and a later `set_permissions` the token is readable by everyone the
/// umask allows. A `chmod` that fails is also an error rather than a `let _`,
/// because a token file the docs call `0600` has to be `0600`.
fn write_token_file(path: &std::path::Path, token: &str) -> std::io::Result<()> {
    use std::io::Write;

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(format!("{token}\n").as_bytes())?;
    file.flush()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // `mode` on open only applies to a file it creates; an existing file
        // keeps whatever mode it had, so it is narrowed here as well.
        let mode = file.metadata()?.permissions().mode() & 0o777;
        if mode != 0o600 {
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(())
}

/// Code graph status.
async fn kg_status(State(state): State<ServerState>) -> impl IntoResponse {
    match kg::status(&state.ctx) {
        Ok(status) => Json(json!({ "ok": true, "data": status })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// Search symbols.
async fn kg_search(
    State(state): State<ServerState>,
    Query(params): Query<SearchParams>,
) -> impl IntoResponse {
    let limit = params.limit.unwrap_or(20);
    if params.q.trim().is_empty() {
        return tool_error("the search query is empty".to_string());
    }
    let query = [params.q];
    match kg::search(&state.ctx, &query, limit) {
        Ok(results) => Json(json!({ "ok": true, "data": results })).into_response(),
        Err(e) => tool_error(e.to_string()),
    }
}

/// Symbol impact.
async fn kg_impact(
    State(state): State<ServerState>,
    Path(symbol): Path<String>,
    Query(params): Query<ImpactParams>,
) -> impl IntoResponse {
    let depth = params.depth.unwrap_or(2);
    match kg::impact(&state.ctx, &symbol, depth) {
        Ok(report) => Json(json!({ "ok": true, "data": report })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// Explore symbol.
async fn kg_explore(
    State(state): State<ServerState>,
    Path(symbol): Path<String>,
) -> impl IntoResponse {
    match kg::explore(&state.ctx, &symbol) {
        Ok(report) => Json(json!({ "ok": true, "data": report })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// References to symbol.
async fn kg_refs(
    State(state): State<ServerState>,
    Path(symbol): Path<String>,
    Query(params): Query<LimitParams>,
) -> impl IntoResponse {
    let limit = params.limit.unwrap_or(100);
    match kg::refs(&state.ctx, &symbol, limit) {
        Ok(report) => Json(json!({ "ok": true, "data": report })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// Callers of symbol.
async fn kg_callers(
    State(state): State<ServerState>,
    Path(symbol): Path<String>,
    Query(params): Query<LimitParams>,
) -> impl IntoResponse {
    let limit = params.limit.unwrap_or(50);
    match kg::callers(&state.ctx, &symbol, limit) {
        Ok(report) => Json(json!({ "ok": true, "data": report })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// Callees of symbol.
async fn kg_callees(
    State(state): State<ServerState>,
    Path(symbol): Path<String>,
    Query(params): Query<LimitParams>,
) -> impl IntoResponse {
    let limit = params.limit.unwrap_or(50);
    match kg::callees(&state.ctx, &symbol, limit) {
        Ok(report) => Json(json!({ "ok": true, "data": report })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// Definition of symbol.
async fn kg_def(State(state): State<ServerState>, Path(symbol): Path<String>) -> impl IntoResponse {
    match kg::def(&state.ctx, &symbol) {
        Ok(report) => Json(json!({ "ok": true, "data": report })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// Vault asof.
async fn vault_asof(
    State(state): State<ServerState>,
    Query(params): Query<AsOfParams>,
) -> impl IntoResponse {
    let limit = params.limit.unwrap_or(50);
    match crate::vault::asof(
        &state.ctx,
        params.at.as_deref(),
        params.knew.as_deref(),
        params.name.as_deref(),
        limit,
    ) {
        Ok(outcome) => Json(json!({ "ok": true, "data": outcome.data })).into_response(),
        Err(e) => tool_error(e.to_string()),
    }
}

/// Vault recall.
async fn vault_recall(
    State(state): State<ServerState>,
    Query(params): Query<RecallParams>,
) -> impl IntoResponse {
    let limit = params.limit.unwrap_or(20);
    let query = [params.q];
    match crate::vault::recall(&state.ctx, &query, limit, params.at.as_deref()) {
        Ok(outcome) => Json(json!({ "ok": true, "data": outcome.data })).into_response(),
        Err(e) => tool_error(e.to_string()),
    }
}

/// Vault history.
async fn vault_history(
    State(state): State<ServerState>,
    Path(name): Path<String>,
) -> impl IntoResponse {
    match crate::vault::history(&state.ctx, &name) {
        Ok(outcome) => Json(json!({ "ok": true, "data": outcome.data })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// Current session.
///
/// `serve` has no session of its own: nothing is attached to this process, and
/// that is a property of the server rather than a missing feature. So "current"
/// is answered with the most recent session on disk, the response says
/// `attached: false`, and a note spells out which of the two it is. A bare
/// `null` was indistinguishable from "no sessions at all", so a caller could
/// not tell an empty store from an unimplemented endpoint.
async fn session_current(State(state): State<ServerState>) -> impl IntoResponse {
    let listed = match crate::session_cmd::list(&state.ctx, true) {
        Ok(outcome) => outcome.data,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": e.to_string() })),
            )
                .into_response();
        }
    };

    let newest = listed
        .get("sessions")
        .and_then(|sessions| sessions.as_array())
        .and_then(|sessions| {
            sessions.iter().max_by_key(|session| {
                session
                    .get("created_ms")
                    .and_then(|ms| ms.as_i64())
                    .unwrap_or(0)
            })
        });

    let data = match newest {
        Some(session) => json!({
            "session": {
                "name": session.get("name"),
                "model": session.get("model"),
                "created_ms": session.get("created_ms"),
                "messages": session.get("messages"),
                "path": session.get("path"),
            },
            "attached": false,
            "note": "serve has no attached session; this is the most recent session on disk",
        }),
        None => json!({
            "session": null,
            "attached": false,
            "note": "no sessions on disk yet — `memnoth session start` creates one",
        }),
    };

    Json(json!({ "ok": true, "data": data })).into_response()
}

/// List sessions.
async fn session_list(State(state): State<ServerState>) -> impl IntoResponse {
    match crate::session_cmd::list(&state.ctx, true) {
        Ok(outcome) => Json(json!({ "ok": true, "data": outcome.data })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

/// The largest request body any route accepts.
const MAX_PROMPT_BODY: usize = 64 * 1024;

/// The longest prompt, in characters.
const MAX_PROMPT_CHARS: usize = 8_000;

/// Messages of context a prompt carries, matching the TUI's window.
const HISTORY_WINDOW: usize = 8;

/// The state of the most recent prompt.
///
/// A turn can outlast the time a phone browser keeps a request open, so the
/// POST only starts it and the page polls for the end.
#[derive(Default)]
struct PhoneTurn {
    id: u64,
    running: bool,
    /// The chat the answer was saved to, once it has been.
    chat: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct PhoneMessage {
    /// The chat to continue; absent for a new one.
    chat: Option<String>,
    content: String,
}

fn api_error(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        Json(json!({ "ok": false, "error": message.into() })),
    )
        .into_response()
}

/// Prompts are saved as sessions, so they cannot honour incognito.
fn refuse_incognito_prompts() -> Result<(), ErrorOutcome> {
    let mode = crate::context::resolve_incognito_mode_from_env(None, None)
        .map_err(|error| ErrorOutcome::usage(format!("{error:#}")))?;
    if mode.is_incognito() {
        return Err(
            ErrorOutcome::usage("--allow-prompts saves chats, and incognito forbids that")
                .with_fix("unset MEMNOTH_INCOGNITO, or drop --allow-prompts"),
        );
    }
    Ok(())
}

/// Chats this server created: `phone-1`, `phone-2`, …
///
/// Only these are appended to. A laptop session may be open in a TUI that
/// holds it in memory and saves the whole file, so a prompt sent to one is
/// answered in a copy instead.
fn is_phone_chat(name: &str) -> bool {
    name.strip_prefix("phone-")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The rows a model may be given: the conversation, plus the summary a
/// compaction left in place of older turns.
fn is_context(message: &Message) -> bool {
    match message.role {
        Role::User | Role::Assistant => true,
        Role::System => message.content.starts_with("Compacted summary of "),
        Role::Tool => false,
    }
}

fn history_of(session: &Session) -> Vec<Exchange> {
    let summary = session
        .messages
        .iter()
        .find(|message| message.role == Role::System && is_context(message));
    let turns: Vec<&Message> = session
        .messages
        .iter()
        .filter(|message| matches!(message.role, Role::User | Role::Assistant))
        .collect();
    let recent = turns.len().saturating_sub(HISTORY_WINDOW);
    summary
        .into_iter()
        .chain(turns[recent..].iter().copied())
        .map(|message| Exchange {
            role: match message.role {
                Role::Assistant => Role::Assistant,
                _ => Role::User,
            },
            text: message.content.clone(),
        })
        .collect()
}

/// A new, unsaved chat under the first free `phone-N`.
fn new_phone_chat(store: &SessionStore) -> anyhow::Result<Session> {
    for index in 1..=9999 {
        let name = format!("phone-{index}");
        if !store.path(&name)?.exists() {
            return store.create(&name);
        }
    }
    anyhow::bail!("too many phone chats; delete some on the laptop")
}

/// Open the chat a prompt continues, copying it when it is not the phone's.
fn open_phone_chat(store: &SessionStore, chat: Option<&str>) -> anyhow::Result<Session> {
    let Some(name) = chat else {
        return new_phone_chat(store);
    };
    let path = store.path(name)?;
    if !path.exists() {
        anyhow::bail!("that chat no longer exists");
    }
    let (source, report) =
        Session::load_tolerant(&path).map_err(|_| anyhow::anyhow!("that chat cannot be read"))?;
    if is_phone_chat(name) && report.is_clean() {
        return store.load(name);
    }
    let mut copy = new_phone_chat(store)?;
    copy.messages = source.messages.into_iter().filter(is_context).collect();
    Ok(copy)
}

/// Run one prompt and save the question with its answer. A failed turn saves
/// nothing, so a chat never holds a question nobody answered.
fn run_phone_message(ctx: &AppContext, message: &PhoneMessage) -> Result<String, String> {
    let store = SessionStore::new(&ctx.sessions_dir);
    let mut session =
        open_phone_chat(&store, message.chat.as_deref()).map_err(|error| error.to_string())?;
    let prompt = message.content.trim();
    let (answer, model) = crate::ask::answer_served(ctx, &history_of(&session), prompt)
        .map_err(|error| error.message)?;
    if answer.text.trim().is_empty() {
        return Err("the model returned an empty answer".to_string());
    }
    session.model = model;
    session.user(prompt);
    session.assistant(answer.text);
    session.account(answer.input_tokens, answer.output_tokens);
    store
        .save(&session)
        .map_err(|_| "the answer arrived but could not be saved on the laptop".to_string())?;
    Ok(session.id)
}

/// Whether this server takes prompts, for the page to show or hide its form.
async fn phone_status(State(state): State<ServerState>) -> impl IntoResponse {
    Json(json!({ "ok": true, "data": { "prompts": state.prompts } }))
}

/// Start a prompt. One runs at a time: each spends the owner's credits, and
/// two saves of one chat would lose a message.
async fn phone_message(
    State(state): State<ServerState>,
    body: Result<Json<PhoneMessage>, JsonRejection>,
) -> Response {
    let Json(message) = match body {
        Ok(body) => body,
        Err(rejection) => return api_error(rejection.status(), rejection.body_text()),
    };
    if message.content.trim().is_empty() {
        return api_error(StatusCode::BAD_REQUEST, "the message is empty");
    }
    if message.content.chars().count() > MAX_PROMPT_CHARS {
        return api_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("the message is longer than {MAX_PROMPT_CHARS} characters"),
        );
    }

    let id = {
        let mut turn = state.turn.lock().unwrap_or_else(|e| e.into_inner());
        if turn.running {
            return api_error(
                StatusCode::CONFLICT,
                "the laptop is still answering another message",
            );
        }
        *turn = PhoneTurn {
            id: turn.id + 1,
            running: true,
            ..PhoneTurn::default()
        };
        turn.id
    };

    let shared = Arc::clone(&state.turn);
    tokio::spawn(async move {
        let result = tokio::task::spawn_blocking(move || run_phone_message(&state.ctx, &message))
            .await
            .unwrap_or_else(|_| Err("the laptop hit an internal error".to_string()));
        let mut turn = shared.lock().unwrap_or_else(|e| e.into_inner());
        turn.running = false;
        match result {
            Ok(chat) => turn.chat = Some(chat),
            Err(error) => turn.error = Some(error),
        }
    });

    (
        StatusCode::ACCEPTED,
        Json(json!({ "ok": true, "data": { "turn": id } })),
    )
        .into_response()
}

/// Where a started prompt has got to.
async fn phone_turn(State(state): State<ServerState>, Path(id): Path<u64>) -> Response {
    let turn = state.turn.lock().unwrap_or_else(|e| e.into_inner());
    if id == 0 || turn.id != id {
        return api_error(StatusCode::NOT_FOUND, "no such prompt");
    }
    Json(json!({ "ok": true, "data": {
        "running": turn.running,
        "chat": turn.chat,
        "error": turn.error,
    } }))
    .into_response()
}

/// One conversation: what the person and the model said.
///
/// System and tool rows are counted, not sent: tool output can hold file
/// contents the reader never asked to publish. A damaged file gives the part
/// that survived, as the session list does.
async fn session_messages(State(state): State<ServerState>, Path(name): Path<String>) -> Response {
    let store = SessionStore::new(&state.ctx.sessions_dir);
    let path = match store.path(&name) {
        Ok(path) => path,
        Err(error) => return api_error(StatusCode::BAD_REQUEST, error.to_string()),
    };
    if !path.exists() {
        return api_error(StatusCode::NOT_FOUND, "that chat does not exist");
    }
    let Ok((session, report)) = Session::load_tolerant(&path) else {
        return api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "that chat cannot be read; its file is damaged",
        );
    };
    let messages: Vec<_> = session
        .messages
        .iter()
        .filter(|message| matches!(message.role, Role::User | Role::Assistant))
        .map(|message| {
            json!({
                "role": message.role,
                "content": message.content,
                "at_ms": message.at_ms,
            })
        })
        .collect();
    let hidden = session.messages.len() - messages.len();
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "ok": true, "data": {
            "name": name,
            "messages": messages,
            "hidden": hidden,
            "damaged": !report.is_clean(),
            "phone_chat": is_phone_chat(&name),
        } })),
    )
        .into_response()
}

/// Query parameters for search.
#[derive(Deserialize)]
struct SearchParams {
    q: String,
    #[serde(rename = "limit")]
    limit: Option<usize>,
}

/// Query parameters for impact.
#[derive(Deserialize)]
struct ImpactParams {
    depth: Option<u32>,
}

/// Query parameters with limit.
#[derive(Deserialize)]
struct LimitParams {
    limit: Option<usize>,
}

/// Query parameters for vault asof.
#[derive(Deserialize)]
struct AsOfParams {
    at: Option<String>,
    knew: Option<String>,
    name: Option<String>,
    limit: Option<usize>,
}

/// Query parameters for vault recall.
#[derive(Deserialize)]
struct RecallParams {
    q: String,
    limit: Option<usize>,
    at: Option<String>,
}

/// Draw a QR code for a phone URL with ANSI half blocks.
///
/// The `qrcode` crate does the encoding (byte mode, chosen version and mask);
/// this only turns its matrix into black-on-white terminal cells so the code
/// scans regardless of the terminal's colour scheme.
pub(crate) mod qr {
    use qrcode::{Color, QrCode};

    pub(crate) fn render_terminal(text: &str) -> Result<Vec<String>, String> {
        let code = QrCode::new(text.as_bytes()).map_err(|error| error.to_string())?;
        let size = code.width();
        let colors = code.to_colors();
        let quiet = 4usize;
        let total = size + quiet * 2;
        let is_dark = |x: usize, y: usize| -> bool {
            if x < quiet || y < quiet {
                return false;
            }
            let (inner_x, inner_y) = (x - quiet, y - quiet);
            if inner_x >= size || inner_y >= size {
                return false;
            }
            colors[inner_y * size + inner_x] == Color::Dark
        };
        let mut lines = Vec::with_capacity(total.div_ceil(2));
        let mut top = 0usize;
        while top < total {
            let bottom = top + 1;
            let mut line = String::with_capacity(total * 12 + 8);
            for x in 0..total {
                let top_dark = is_dark(x, top);
                let bottom_dark = bottom < total && is_dark(x, bottom);
                line.push_str(match (top_dark, bottom_dark) {
                    (true, true) => "\x1b[30;40m\u{2580}",
                    (true, false) => "\x1b[30;107m\u{2580}",
                    (false, true) => "\x1b[97;40m\u{2580}",
                    (false, false) => "\x1b[97;107m\u{2580}",
                });
            }
            line.push_str("\x1b[0m");
            lines.push(line);
            top += 2;
        }
        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use tower::ServiceExt;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(*name, value.parse().expect("a valid header"));
        }
        map
    }

    #[test]
    fn bearer_token_is_read_regardless_of_scheme_case() {
        let map = headers(&[("authorization", "bearer abc123")]);
        assert_eq!(bearer(&map), Some("abc123"));

        let map = headers(&[("authorization", "Basic abc123")]);
        assert_eq!(bearer(&map), None, "only a bearer token is accepted");

        let map = headers(&[("authorization", "Bearer    ")]);
        assert_eq!(bearer(&map), None, "an empty token is not a token");
    }

    #[test]
    fn token_comparison_rejects_prefixes_and_length_changes() {
        assert!(token_matches(Some("correct-horse"), "correct-horse"));
        assert!(!token_matches(Some("correct-hors"), "correct-horse"));
        assert!(!token_matches(Some("correct-horse "), "correct-horse"));
        assert!(!token_matches(Some(""), "correct-horse"));
        assert!(!token_matches(None, "correct-horse"));
    }

    #[test]
    fn host_guard_accepts_the_names_that_mean_this_machine() {
        for host in [
            "localhost:3030",
            "LocalHost",
            "127.0.0.1:3030",
            "[::1]:3030",
        ] {
            let map = headers(&[("host", host)]);
            assert!(host_allowed(&map, "127.0.0.1"), "{host} should be allowed");
        }
    }

    #[test]
    fn host_guard_refuses_a_rebound_name() {
        // This is the DNS-rebinding case: the browser connects to 127.0.0.1 but
        // the Host header is the attacker's name.
        let map = headers(&[("host", "attacker.example:3030")]);
        assert!(!host_allowed(&map, "127.0.0.1"));
    }

    #[test]
    fn host_guard_refuses_a_request_with_no_host() {
        assert!(!host_allowed(&headers(&[]), "127.0.0.1"));
    }

    #[test]
    fn wildcard_bind_accepts_another_machines_name_for_this_host() {
        // Binding the wildcard is the person's explicit decision to be reachable
        // by other machines, so their name for this host cannot be known here.
        let map = headers(&[("host", "box.lan:3030")]);
        assert!(host_allowed(&map, "0.0.0.0"));
    }

    #[test]
    fn a_bind_outside_loopback_is_not_private() {
        assert!(binds_privately("127.0.0.1"));
        assert!(binds_privately("localhost"));
        assert!(!binds_privately("0.0.0.0"));
        assert!(!binds_privately("::"));
        assert!(!binds_privately("192.168.1.5"));
    }

    #[test]
    fn render_serve_status_is_one_line_with_lowercase_bool() {
        assert_eq!(
            render_serve_status(true, 3030),
            "serve bound=true port=3030"
        );
        assert_eq!(
            render_serve_status(false, 3030),
            "serve bound=false port=3030"
        );
        assert_eq!(render_serve_status(false, 0), "serve bound=false port=0");
        assert_eq!(
            render_serve_status(true, 65535),
            "serve bound=true port=65535"
        );
    }

    #[test]
    fn base64_helper_matches_known_values() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn phone_page_is_static_and_csp_hashes_the_inline_blocks() {
        let page = page_html();
        assert!(page.contains("<!doctype html>"), "page markup missing");
        assert!(
            page.contains("textContent"),
            "rendering must use textContent"
        );
        assert!(
            !page.contains("innerHTML"),
            "rendering must never use innerHTML"
        );
        assert!(page.contains("encodeURIComponent"));
        assert!(
            page.contains("history.replaceState"),
            "page must strip the token from the address bar"
        );
        assert!(page.contains("sessionStorage"));
        assert!(
            !page.contains("localStorage"),
            "the token must stay in sessionStorage, never localStorage"
        );
        assert!(
            page.contains("response.status === 401") && page.contains("forgetToken"),
            "a 401 must clear the token and ask for a new scan"
        );
        assert!(
            page.contains("version.summary") && page.contains("version.snapshot"),
            "history must show the live version's summary"
        );
        assert!(
            page.contains("aria-labelledby=\"history-title\"")
                && page.contains("id=\"history-title\""),
            "the history section label must point at an element that exists"
        );
        assert!(
            !page.contains("aria-labelledby=\"history-heading\""),
            "the history section must not point at a missing id"
        );
        assert!(page.contains(PHONE_JS));
        assert!(page.contains(PHONE_CSS));
        let csp = page_csp();
        assert!(csp.starts_with("default-src 'none';"));
        assert!(csp.contains(&format!("script-src 'sha256-{}'", csp_hash(PHONE_JS))));
        assert!(csp.contains(&format!("style-src 'sha256-{}'", csp_hash(PHONE_CSS))));
        assert!(!csp.contains("unsafe-inline"));
        assert!(csp.contains("connect-src 'self'"));
    }

    fn serve_args(host: Option<&str>, token: Option<&str>, phone: bool) -> crate::cli::ServeArgs {
        crate::cli::ServeArgs {
            port: 3030,
            host: host.map(str::to_string),
            phone,
            allow_prompts: false,
            yes: false,
            cors: false,
            token: token.map(str::to_string),
            graph_path: None,
            json: false,
        }
    }

    #[test]
    fn phone_conflicts_are_usage_errors_but_plain_phone_is_allowed() {
        assert!(validate_serve_flags(&serve_args(None, None, true)).is_ok());
        assert!(validate_serve_flags(&serve_args(Some("127.0.0.1"), Some("tok"), false)).is_ok());

        let with_token = validate_serve_flags(&serve_args(None, Some("tok"), true))
            .expect_err("--phone --token must be refused");
        assert_eq!(with_token.code, ExitCode::Usage as u8);
        assert!(with_token.message.contains("--phone"));
        assert!(with_token.message.contains("--token"));

        let with_host = validate_serve_flags(&serve_args(Some("192.168.1.5"), None, true))
            .expect_err("--phone --host must be refused");
        assert_eq!(with_host.code, ExitCode::Usage as u8);
        assert!(with_host.message.contains("--phone"));
        assert!(with_host.message.contains("--host"));

        assert!(phone_conflict(false, Some("127.0.0.1"), Some("tok")).is_none());
    }

    #[test]
    fn tui_serve_parser_refuses_phone_with_host_or_token() {
        for line in [
            "/serve --phone --token tok",
            "/serve --phone --host 192.168.1.5",
        ] {
            match crate::tui::app::parse_line(line) {
                crate::tui::app::Parsed::Usage(message) => {
                    assert!(message.contains("--phone"), "{line}: {message}");
                }
                _ => panic!("{line} must be a usage error"),
            }
        }
        match crate::tui::app::parse_line("/serve --phone") {
            crate::tui::app::Parsed::Info(message) => {
                assert!(message.contains("memnoth serve --phone"), "{message}");
            }
            _ => panic!("plain /serve --phone must still work"),
        }
    }

    #[test]
    fn phone_token_is_fresh_and_never_touches_the_saved_file() {
        let dir = tempfile::tempdir().expect("a temp home");
        let saved = "saved-token-must-not-be-reused-7f3a";
        let path = dir.path().join("serve.token");
        std::fs::write(&path, format!("{saved}\n")).expect("write saved token file");

        let first = choose_token(dir.path(), &serve_args(None, None, true))
            .expect("choose the phone token");
        let second = choose_token(dir.path(), &serve_args(None, None, true))
            .expect("choose a second phone token");
        assert!(matches!(first.source, TokenSource::Phone));
        assert_ne!(first.value, saved);
        assert_ne!(first.value, second.value);
        assert_ne!(first.value.len(), 0);
        assert_eq!(
            std::fs::read_to_string(&path).expect("read saved token file"),
            format!("{saved}\n"),
            "--phone must not rewrite the saved token file"
        );
    }

    #[test]
    fn phone_banner_puts_the_token_in_the_fragment_and_warns_about_vpn() {
        let addr: SocketAddr = "192.168.1.5:3030".parse().expect("a socket address");
        let token = "a".repeat(64);
        let lines = phone_info_lines(&addr, &token);
        assert_eq!(
            lines[0],
            format!("Phone URL: http://192.168.1.5:3030/#token={token}")
        );
        assert!(
            !lines[0].contains("?token="),
            "token must not be in a query"
        );
        let all = lines.join("\n");
        assert!(all.contains("plain HTTP"));
        assert!(all.contains("trusted Wi-Fi"));
        assert!(all.contains("VPN") && all.contains("wrong"));
    }

    #[test]
    fn a_phone_url_renders_as_half_blocks() {
        let url = format!("http://192.168.100.100:65535/#token={}", "a".repeat(64));
        let lines = qr::render_terminal(&url).expect("phone URL encodes");
        assert!(!lines.is_empty());
        assert!(lines.iter().any(|line| line.contains('▀')));
    }

    fn guarded_router(token: &str) -> Router {
        Router::new()
            .route("/secret", get(|| async { "secret" }))
            .route_layer(middleware::from_fn_with_state(
                Guard {
                    token: Arc::from(token),
                    bound: "127.0.0.1".to_string(),
                },
                authorize,
            ))
    }

    async fn call(token: Option<&str>) -> StatusCode {
        let mut builder = Request::builder()
            .uri("/secret")
            .header("host", "127.0.0.1:3030");
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        let request = builder.body(Body::empty()).expect("a valid request");
        guarded_router("tok")
            .oneshot(request)
            .await
            .expect("the router answers")
            .status()
    }

    #[tokio::test]
    async fn a_request_without_the_token_never_reaches_the_handler() {
        assert_eq!(call(None).await, StatusCode::UNAUTHORIZED);
        assert_eq!(call(Some("wrong")).await, StatusCode::UNAUTHORIZED);
        assert_eq!(call(Some("tok")).await, StatusCode::OK);
    }

    #[test]
    fn invalid_input_is_400_and_infrastructure_faults_stay_500() {
        let bad = tool_error("invalid --at value: yesterday".to_string());
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
        let empty = tool_error("the search query is empty".to_string());
        assert_eq!(empty.status(), StatusCode::BAD_REQUEST);
        let fault = tool_error("failed to open graph: disk I/O error".to_string());
        assert_eq!(fault.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[tokio::test]
    async fn query_rejections_are_converted_to_json_bad_requests() {
        #[derive(Deserialize)]
        struct Q {
            q: String,
        }
        async fn needs_q(Query(params): Query<Q>) {
            let _ = params.q;
        }
        let app = Router::new()
            .route("/needs-q", get(needs_q))
            .layer(middleware::from_fn(json_rejections));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/needs-q")
                    .header("host", "127.0.0.1")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(
            response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.starts_with("application/json")),
            "rejection must be JSON"
        );
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .expect("body");
        let value: serde_json::Value = serde_json::from_slice(&bytes).expect("JSON body");
        assert_eq!(value["ok"], false);
        assert!(
            value["error"]
                .as_str()
                .is_some_and(|text| text.contains("missing field") && text.contains("q")),
            "{value}"
        );
    }
}
