//! Wave-6 F149 — auto team wiki, regenerated from vault + graph sources.
//!
//! A wiki is only useful if a reader can trace every sentence back to the
//! note or symbol it came from. This module takes a flat set of *sources*
//! (`(id, text)` pairs — a vault note id with its body, a graph symbol id with
//! its extracted text) and regenerates a cited, exportable set of pages.
//!
//! # Contract: no orphan claims
//!
//! A claim is published on a page only when every `[@id]` citation it carries
//! resolves to a source in the supplied set. A claim with no citation, or with
//! a citation to an unknown id, is **refused** — it never reaches a page. A
//! claim that cites a source marked stale is **demoted** into a separate list
//! rather than being presented as current. There is no path on which a claim
//! can appear as current without resolvable, fresh evidence.
//!
//! Every decision, including refusals, leaves a [`Receipt`]. The caller can
//! record, show, or replay those receipts; the module never needs to be
//! trusted to remember what it decided. The generated [`Value`] carries the
//! receipts beside the pages and an `invariant` flag so a downstream consumer
//! can reject a document that violates the citation rule without re-deriving
//! it.
//!
//! # Source text format
//!
//! Metadata lines start with `@` and are not claims:
//!
//! - `@page <name>` — the page that the following claims belong to
//!   (default [`DEFAULT_PAGE`]).
//! - `@stale [reason]` or `@freshness: stale` — mark the whole source stale;
//!   every claim citing it is demoted.
//!
//! Every other non-empty line is a claim. Inline `[@id]` markers are
//! citations; they are stripped from the displayed claim text and recorded in
//! the claim's `sources` list.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own; the crate wires it in with `mod auto_wiki;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag carried by every document this module emits.
pub const SCHEMA: &str = "mn-auto-wiki/1";

/// Page used when a source does not declare `@page`.
pub const DEFAULT_PAGE: &str = "Wiki";

/// Why a claim received the decision it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Every citation resolved to a fresh source; the claim is published.
    Cited,
    /// The claim carried no citation, so nothing could back it.
    Uncited,
    /// The claim cited an id that is not in the source set.
    UnresolvedSource,
    /// The claim cited a source marked stale, so it is demoted.
    StaleSource,
}

impl Reason {
    /// Stable, machine-readable spelling of this reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Cited => "cited",
            Reason::Uncited => "uncited",
            Reason::UnresolvedSource => "unresolved_source",
            Reason::StaleSource => "stale_source",
        }
    }
}

/// Where a claim landed after evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Published as current on a page.
    Cited,
    /// Kept out of the wiki entirely.
    Refused,
    /// Published in the demoted list, not as current evidence.
    Demoted,
}

impl Decision {
    /// Stable, machine-readable spelling of this decision.
    pub fn as_str(self) -> &'static str {
        match self {
            Decision::Cited => "cited",
            Decision::Refused => "refused",
            Decision::Demoted => "demoted",
        }
    }
}

/// A published claim with the source ids that back it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    /// Claim text with inline citation markers removed.
    pub text: String,
    /// Resolved source ids. Never empty for a published claim.
    pub sources: Vec<String>,
}

impl Claim {
    /// Render a claim as JSON-shaped data.
    pub fn to_value(&self) -> Value {
        Value::Obj(vec![
            ("text".to_owned(), Value::Str(self.text.clone())),
            (
                "sources".to_owned(),
                Value::Arr(self.sources.iter().cloned().map(Value::Str).collect()),
            ),
        ])
    }
}

/// One page of the generated wiki.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// Page title, from `@page` or [`DEFAULT_PAGE`].
    pub title: String,
    /// Current, fully cited claims.
    pub claims: Vec<Claim>,
    /// Claims whose evidence was stale, kept separate from current claims.
    pub demoted: Vec<Claim>,
}

/// The audit record for a single claim decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    /// The claim text that was evaluated.
    pub claim: String,
    /// The citation ids the claim carried, resolved or not.
    pub sources: Vec<String>,
    /// Where the claim landed.
    pub decision: Decision,
    /// Why it landed there.
    pub reason: Reason,
}

impl Receipt {
    /// Render this receipt as JSON-shaped data.
    pub fn to_value(&self) -> Value {
        Value::Obj(vec![
            ("claim".to_owned(), Value::Str(self.claim.clone())),
            (
                "sources".to_owned(),
                Value::Arr(self.sources.iter().cloned().map(Value::Str).collect()),
            ),
            (
                "decision".to_owned(),
                Value::Str(self.decision.as_str().to_owned()),
            ),
            (
                "reason".to_owned(),
                Value::Str(self.reason.as_str().to_owned()),
            ),
        ])
    }
}

/// A regenerated wiki: pages, one receipt per claim, and the source ids used.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wiki {
    /// Every source id supplied to [`build`].
    pub source_ids: Vec<String>,
    /// Pages in first-seen order.
    pub pages: Vec<Page>,
    /// One receipt per evaluated claim, in source and line order.
    pub receipts: Vec<Receipt>,
}

impl Wiki {
    /// True when every published claim (current *and* demoted) carries at
    /// least one source id and all of its ids resolve to a supplied source.
    /// This is the no-orphan-claims invariant asserted by the generated
    /// document and by the receipt tests.
    pub fn published_claims_are_cited(&self, source_ids: &[String]) -> bool {
        self.pages
            .iter()
            .flat_map(|page| page.claims.iter().chain(page.demoted.iter()))
            .all(|claim| {
                !claim.sources.is_empty()
                    && claim
                        .sources
                        .iter()
                        .all(|id| source_ids.iter().any(|known| known == id))
            })
    }

    /// Render the whole wiki as JSON-shaped data.
    pub fn to_value(&self) -> Value {
        let pages = self
            .pages
            .iter()
            .map(|page| {
                Value::Obj(vec![
                    ("title".to_owned(), Value::Str(page.title.clone())),
                    (
                        "claims".to_owned(),
                        Value::Arr(page.claims.iter().map(Claim::to_value).collect()),
                    ),
                    (
                        "demoted".to_owned(),
                        Value::Arr(page.demoted.iter().map(Claim::to_value).collect()),
                    ),
                ])
            })
            .collect();
        let receipts: Vec<Value> = self.receipts.iter().map(Receipt::to_value).collect();
        let cited = self
            .receipts
            .iter()
            .filter(|receipt| receipt.decision == Decision::Cited)
            .count() as u64;
        let refused = self
            .receipts
            .iter()
            .filter(|receipt| receipt.decision == Decision::Refused)
            .count() as u64;
        let demoted = self
            .receipts
            .iter()
            .filter(|receipt| receipt.decision == Decision::Demoted)
            .count() as u64;

        Value::Obj(vec![
            ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
            ("pages".to_owned(), Value::Arr(pages)),
            ("receipts".to_owned(), Value::Arr(receipts)),
            (
                "counts".to_owned(),
                Value::Obj(vec![
                    ("cited".to_owned(), Value::Num(cited)),
                    ("refused".to_owned(), Value::Num(refused)),
                    ("demoted".to_owned(), Value::Num(demoted)),
                ]),
            ),
            (
                "invariant".to_owned(),
                Value::Obj(vec![(
                    "published_claims_are_cited".to_owned(),
                    Value::Bool(self.published_claims_are_cited(&self.source_ids)),
                )]),
            ),
        ])
    }
}

/// Metadata parsed from one source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SourceMeta {
    page: Option<String>,
    stale: bool,
}

/// Parse the `@` metadata lines of a source.
fn parse_meta(text: &str) -> SourceMeta {
    let mut meta = SourceMeta::default();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("@page") {
            if let Some(title) = rest.strip_prefix(' ') {
                let title = title.trim();
                if !title.is_empty() {
                    meta.page = Some(title.to_owned());
                }
            }
        } else if is_stale_line(trimmed) {
            meta.stale = true;
        }
    }
    meta
}

/// Whether a metadata line marks the source stale.
fn is_stale_line(trimmed: &str) -> bool {
    trimmed == "@stale"
        || trimmed.starts_with("@stale ")
        || trimmed.eq_ignore_ascii_case("@freshness: stale")
        || trimmed.eq_ignore_ascii_case("@freshness stale")
}

/// Non-empty, non-metadata lines, in order.
fn extract_claims(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('@'))
        .map(str::to_owned)
        .collect()
}

/// Read `[@id]` citation markers from a claim, de-duplicated in first-seen
/// order. Byte indexing stays on UTF-8 character boundaries because the
/// marker delimiters are ASCII.
fn citations(claim: &str) -> Vec<String> {
    let bytes = claim.as_bytes();
    let mut out: Vec<String> = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'[' && index + 1 < bytes.len() && bytes[index + 1] == b'@' {
            let rest = &claim[index + 2..];
            if let Some(end) = rest.find(']') {
                let id = rest[..end].trim();
                if !id.is_empty() && !out.iter().any(|seen| seen == id) {
                    out.push(id.to_owned());
                }
                index += 2 + end + 1;
                continue;
            }
        }
        let ch = claim[index..]
            .chars()
            .next()
            .expect("index is on a char boundary");
        index += ch.len_utf8();
    }
    out
}

/// Remove `[@id]` markers and normalize whitespace for display.
fn strip_citations(claim: &str) -> String {
    let bytes = claim.as_bytes();
    let mut out = String::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'[' && index + 1 < bytes.len() && bytes[index + 1] == b'@' {
            let rest = &claim[index + 2..];
            if let Some(end) = rest.find(']') {
                index += 2 + end + 1;
                continue;
            }
        }
        let ch = claim[index..]
            .chars()
            .next()
            .expect("index is on a char boundary");
        out.push(ch);
        index += ch.len_utf8();
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Add a claim to a page, creating the page on first use.
fn push_claim(pages: &mut Vec<Page>, title: &str, claim: Claim, demoted: bool) {
    if let Some(index) = pages.iter().position(|page| page.title == title) {
        if demoted {
            pages[index].demoted.push(claim);
        } else {
            pages[index].claims.push(claim);
        }
        return;
    }
    let mut page = Page {
        title: title.to_owned(),
        claims: Vec::new(),
        demoted: Vec::new(),
    };
    if demoted {
        page.demoted.push(claim);
    } else {
        page.claims.push(claim);
    }
    pages.push(page);
}

/// One source prepared for evaluation.
struct Prepared {
    id: String,
    stale: bool,
    page: String,
    claims: Vec<String>,
}

/// Build a typed wiki from sources. Refused claims are recorded but never
/// published; demoted claims are recorded and published only in `demoted`.
pub fn build(sources: &[(String, String)]) -> Wiki {
    let prepared: Vec<Prepared> = sources
        .iter()
        .map(|(id, text)| {
            let meta = parse_meta(text);
            Prepared {
                id: id.clone(),
                stale: meta.stale,
                page: meta.page.unwrap_or_else(|| DEFAULT_PAGE.to_owned()),
                claims: extract_claims(text),
            }
        })
        .collect();
    let source_ids: Vec<String> = prepared.iter().map(|source| source.id.clone()).collect();
    let mut wiki = Wiki {
        source_ids: source_ids.clone(),
        pages: Vec::new(),
        receipts: Vec::new(),
    };

    for source in &prepared {
        for raw in &source.claims {
            let ids = citations(raw);
            let text = strip_citations(raw);
            let (decision, reason) = if ids.is_empty() {
                (Decision::Refused, Reason::Uncited)
            } else if ids
                .iter()
                .any(|id| !source_ids.iter().any(|known| known == id))
            {
                (Decision::Refused, Reason::UnresolvedSource)
            } else if ids
                .iter()
                .any(|id| prepared.iter().any(|other| other.id == *id && other.stale))
            {
                (Decision::Demoted, Reason::StaleSource)
            } else {
                (Decision::Cited, Reason::Cited)
            };

            wiki.receipts.push(Receipt {
                claim: text.clone(),
                sources: ids.clone(),
                decision,
                reason,
            });

            let claim = Claim { text, sources: ids };
            match decision {
                Decision::Cited => push_claim(&mut wiki.pages, &source.page, claim, false),
                Decision::Demoted => push_claim(&mut wiki.pages, &source.page, claim, true),
                Decision::Refused => {}
            }
        }
    }

    wiki
}

/// Generate a cited wiki document as JSON-shaped data.
pub fn generate(sources: &[(String, String)]) -> Value {
    build(sources).to_value()
}

/// Render citations as a trailing Markdown suffix.
fn cite_suffix(ids: &[String]) -> String {
    ids.iter()
        .map(|id| format!("[@{id}]"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Export a wiki as Markdown with current claims and a demoted section.
pub fn export_markdown(wiki: &Wiki) -> String {
    let mut out = String::new();
    for page in &wiki.pages {
        let _ = writeln!(out, "# {}", page.title);
        let _ = writeln!(out);
        for claim in &page.claims {
            let _ = writeln!(out, "- {} {}", claim.text, cite_suffix(&claim.sources));
        }
        if !page.demoted.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "## Demoted (stale evidence)");
            for claim in &page.demoted {
                let _ = writeln!(out, "- {} {}", claim.text, cite_suffix(&claim.sources));
            }
        }
        let _ = writeln!(out);
    }
    out
}

/// Input to [`run`]: the sources to regenerate the wiki from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    /// `(id, text)` pairs: vault note or graph symbol ids with their bodies.
    pub sources: Vec<(String, String)>,
}

impl Args {
    /// Build args from a source set.
    pub fn new(sources: Vec<(String, String)>) -> Self {
        Self { sources }
    }
}

/// Error returned when a source set cannot be reported safely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    /// An error with a human-readable cause.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The cause.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Result alias used by this module.
pub type Result<T> = std::result::Result<T, Error>;

/// Regenerate the wiki and attach a Markdown export.
///
/// Fails closed on an empty or duplicated source id: an id is the only way a
/// reader can resolve a citation, so an ambiguous id must not be published.
pub fn run(args: &Args) -> Result<Value> {
    let mut seen: Vec<&str> = Vec::with_capacity(args.sources.len());
    for (id, _) in &args.sources {
        if id.is_empty() {
            return Err(Error::new("source id must not be empty"));
        }
        if seen.contains(&id.as_str()) {
            return Err(Error::new(format!("duplicate source id: {id}")));
        }
        seen.push(id);
    }

    let wiki = build(&args.sources);
    let mut value = wiki.to_value();
    if let Value::Obj(fields) = &mut value {
        fields.push(("export".to_owned(), Value::Str(export_markdown(&wiki))));
    }
    Ok(value)
}

/// A small JSON-shaped value so a wiki can be rendered without a dependency
/// on a JSON crate. Maps to `serde_json::Value` at the crate edge.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON unsigned integer.
    Num(u64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, insertion ordered.
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// Look up a field by key on an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Borrow the string of a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow the items of an array value.
    pub fn as_arr(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Str(s) => write_json_string(s, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Obj(fields) => {
            out.push('{');
            for (index, (key, val)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json_string(key, out);
                out.push(':');
                write_json(val, out);
            }
            out.push('}');
        }
    }
}

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if c < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
