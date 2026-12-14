//! Wave-6 F143 — team context search over a cross-repo index, with per-repo receipts.
//!
//! The index is the team knowledge graph in its simplest portable form: one row
//! per `(source, content)` pair, where `source` names a repository (or a cited
//! file inside one) and `content` is the claim that repo contributes. A question
//! put to the team is answered by matching terms across all rows, and every row
//! that survives is returned as a [`Hit`] — a per-repo receipt that names the
//! source, shows the excerpt actually used, and states why that excerpt looks
//! the way it does ([`TrimReason`]).
//!
//! # Trim is measured, never guessed
//!
//! A row is either shown in full, shown as a bounded excerpt, or not shown at
//! all. The reason recorded on the receipt is exactly the branch taken: no row
//! is called `denied_source` unless a deny marker was present, and no excerpt
//! is called [`TrimReason::ExcerptShortened`] unless its characters were cut.
//! An excerpt is a plain character window with no ellipses added, so the text
//! on the receipt is always text that appears verbatim in the source row.
//!
//! # Deny is fail-closed and leaves no content behind
//!
//! A source whose name begins with [`DENIED_PREFIX`] is denied to the viewer.
//! It is trimmed before matching, so `search` never returns it and no part of
//! its content reaches an answer. `receipts` still accounts for the row so the
//! counts reconcile; that receipt names the source and the reason but carries
//! an empty excerpt, never the withheld content. This is the same partition
//! rule the permission-aware retrieval core uses: skipped rows contribute to
//! counts, not to what the reader can see.
//!
//! Pure over its arguments: no files, network, clock or model. Loading the graph
//! and deciding which sources a viewer may grant is the caller's job; this
//! module only trims what it is given and accounts for what it trimmed.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Schema tag for the answer document.
pub const SCHEMA: &str = "mn-team-context-search/1";

/// Maximum number of characters a shown excerpt may contain.
pub const EXCERPT_LIMIT: usize = 160;

/// Leading marker on a source the viewer is denied. The marker is removed from
/// any receipt; the content behind it is never copied into an answer.
pub const DENIED_PREFIX: &str = "!";

/// Why a row was shown as it was, or not shown at all.
///
/// Wire labels are stable snake_case strings so a receipt can be compared across
/// builds without guessing at renamed variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrimReason {
    /// The whole content was shown; nothing was cut.
    IncludedFull,
    /// The content matched but was cut to an [`EXCERPT_LIMIT`] character window.
    ExcerptShortened,
    /// The source carried the deny marker; no content was shown.
    DeniedSource,
    /// The source name was blank; there was nothing citable.
    EmptySource,
    /// The content was blank; there was nothing to show.
    EmptyEntry,
    /// No query term occurred in the content.
    NoMatch,
}

impl TrimReason {
    /// The stable wire label for this reason.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::IncludedFull => "included_full",
            Self::ExcerptShortened => "excerpt_shortened",
            Self::DeniedSource => "denied_source",
            Self::EmptySource => "empty_source",
            Self::EmptyEntry => "empty_entry",
            Self::NoMatch => "no_match",
        }
    }

    /// Whether this reason describes a row that was actually shown.
    #[must_use]
    pub fn is_shown(&self) -> bool {
        matches!(self, Self::IncludedFull | Self::ExcerptShortened)
    }
}

/// One shown row: a per-repo receipt naming its source and trim reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hit {
    /// The repository (or cited file) that contributed this row, with any deny
    /// marker removed. A hit is only ever produced for a granted source.
    pub source: String,
    /// The excerpt actually shown: a verbatim window of the row's content.
    pub excerpt: String,
    /// How many distinct query terms occurred in the content.
    pub score: usize,
    /// Why the excerpt is full or shortened.
    pub trim_reason: TrimReason,
}

/// One accounting row for every offered index row, shown or not.
///
/// A skipped row keeps its source and reason but its excerpt is always empty:
/// the reader can see that something was withheld and why, never what it said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoReceipt {
    pub source: String,
    pub trim_reason: TrimReason,
    /// Whether this row became a [`Hit`] in the answer.
    pub shown: bool,
    /// Empty whenever `shown` is false.
    pub excerpt: String,
}

/// The full answer: shown hits, the trim partition, and one receipt per row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchAnswer {
    pub schema: String,
    pub query: String,
    pub offered_count: usize,
    pub shown_count: usize,
    pub skipped_count: usize,
    pub hits: Vec<Hit>,
    pub receipts: Vec<RepoReceipt>,
}

impl SearchAnswer {
    /// Whether the three counts partition the offered rows and match the
    /// vectors that carry them.
    #[must_use]
    pub fn accounting_holds(&self) -> bool {
        self.offered_count == self.shown_count + self.skipped_count
            && self.shown_count == self.hits.len()
            && self.offered_count == self.receipts.len()
    }
}

/// Arguments to the search entry point.
///
/// `index` is the cross-repo graph handed in by the caller: `(source, content)`.
/// Keeping it on the arguments makes [`run`] pure and lets a caller decide how
/// to resolve viewer grants before any row reaches this module.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TeamSearchArgs {
    /// The org-wide question. Empty queries are refused by [`run`].
    pub query: String,
    /// Candidate rows from every repository in scope.
    pub index: Vec<(String, String)>,
}

/// Lowercase alphanumeric terms from `query`, sorted and deduplicated.
fn terms(query: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in query.chars() {
        if ch.is_alphanumeric() {
            current.extend(ch.to_lowercase());
        } else if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out.sort();
    out.dedup();
    out
}

/// A bounded, verbatim window of `content` around its earliest query term.
///
/// No ellipses are added: an excerpt is only ever characters that occur in the
/// source row, so the receipt cannot be accused of showing text nobody wrote.
fn excerpt(content: &str, terms: &[String]) -> (String, bool) {
    let chars: Vec<char> = content.chars().collect();
    if chars.len() <= EXCERPT_LIMIT {
        return (content.to_string(), false);
    }
    let folded = content.to_lowercase();
    let anchor_byte = terms
        .iter()
        .filter_map(|term| folded.find(term.as_str()))
        .min()
        .unwrap_or(0);
    let anchor_char = folded[..anchor_byte]
        .chars()
        .count()
        .min(chars.len().saturating_sub(1));
    let mut start = anchor_char.saturating_sub(EXCERPT_LIMIT / 2);
    let end = (start + EXCERPT_LIMIT).min(chars.len());
    start = end.saturating_sub(EXCERPT_LIMIT);
    (chars[start..end].iter().collect(), true)
}

/// Classify one row. The reason returned here is the reason reported on both
/// [`Hit`] and [`RepoReceipt`]; there is a single source of truth for the trim.
fn classify(source: &str, content: &str, query_terms: &[String]) -> (TrimReason, usize, String) {
    let visible_source = source.strip_prefix(DENIED_PREFIX).unwrap_or(source);
    if visible_source.trim().is_empty() {
        return (TrimReason::EmptySource, 0, String::new());
    }
    if visible_source.len() != source.len() {
        return (TrimReason::DeniedSource, 0, String::new());
    }
    if content.trim().is_empty() {
        return (TrimReason::EmptyEntry, 0, String::new());
    }
    if query_terms.is_empty() {
        return (TrimReason::NoMatch, 0, String::new());
    }
    let folded = content.to_lowercase();
    let score = query_terms
        .iter()
        .filter(|term| folded.contains(term.as_str()))
        .count();
    if score == 0 {
        return (TrimReason::NoMatch, 0, String::new());
    }
    let (text, shortened) = excerpt(content, query_terms);
    let reason = if shortened {
        TrimReason::ExcerptShortened
    } else {
        TrimReason::IncludedFull
    };
    (reason, score, text)
}

/// Answer an org-wide question across `index`.
///
/// Denied, blank and unmatched rows never become hits: `search` returns only
/// rows a viewer may see, each carrying its source and trim reason as a receipt.
pub fn search(index: &[(String, String)], query: &str) -> Vec<Hit> {
    let query_terms = terms(query);
    let mut hits = Vec::new();
    for (source, content) in index {
        let (trim_reason, score, excerpt) = classify(source, content, &query_terms);
        if !trim_reason.is_shown() {
            continue;
        }
        hits.push(Hit {
            source: source.to_string(),
            excerpt,
            score,
            trim_reason,
        });
    }
    hits
}

/// One receipt per offered row, in index order, including skipped rows.
///
/// A skipped row's receipt names its source and reason but carries no content;
/// this is how the answer reconciles without revealing what was withheld.
pub fn receipts(index: &[(String, String)], query: &str) -> Vec<RepoReceipt> {
    let query_terms = terms(query);
    index
        .iter()
        .map(|(source, content)| {
            let visible_source = source.strip_prefix(DENIED_PREFIX).unwrap_or(source);
            let (trim_reason, _score, text) = classify(source, content, &query_terms);
            let shown = trim_reason.is_shown();
            RepoReceipt {
                source: visible_source.to_string(),
                trim_reason,
                shown,
                excerpt: if shown { text } else { String::new() },
            }
        })
        .collect()
}

/// Assemble the full answer with its trim accounting.
pub fn answer(index: &[(String, String)], query: &str) -> SearchAnswer {
    let hits = search(index, query);
    let receipts = receipts(index, query);
    let shown_count = hits.len();
    let offered_count = index.len();
    SearchAnswer {
        schema: SCHEMA.to_string(),
        query: query.to_string(),
        offered_count,
        shown_count,
        skipped_count: offered_count - shown_count,
        hits,
        receipts,
    }
}

/// Entry point returning the JSON answer document.
///
/// An empty question is refused rather than answered with a list that reads as
/// "nothing found". An empty index is different: it is an honest offer of zero
/// rows and is reported as such.
///
/// # Errors
///
/// Returns an error for an empty question or when the answer cannot be encoded
/// as JSON.
pub fn run(args: &TeamSearchArgs) -> Result<Value> {
    if args.query.trim().is_empty() {
        bail!("team context search needs a question; an empty query has no answer");
    }
    let answer = answer(&args.index, &args.query);
    serde_json::to_value(&answer).context("encode team context search answer")
}

/// A compact line for a receipt: source, reason and the shown excerpt length.
/// Pure over the hit; it never reads the withheld content.
#[must_use]
pub fn render_hit(hit: &Hit) -> String {
    json!({
        "source": hit.source,
        "trim_reason": hit.trim_reason.as_str(),
        "excerpt_chars": hit.excerpt.chars().count(),
    })
    .to_string()
}
