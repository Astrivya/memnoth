//! Typed symbol queries: the intermediate representation and the pure
//! translation from the existing `kg` verb arguments into it.
//!
//! This slice is types and translation only. Nothing here opens the graph,
//! runs a query, or adds a CLI or MCP spelling; the execution engine and the
//! surface are a later slice. What this module fixes now is the shape every
//! surface will share, so a name, a qualified symbol and a file path can
//! never again be passed through one `String` argument and confused for one
//! another at the call site.
//!
//! Translation preserves what the verbs in this module claim today:
//!
//! * every translated query carries the lexical precision floor, because the
//!   edges behind the current answers are name matches (see `kg_precision`
//!   in the parent module) — raising the floor is a surface decision, made
//!   with [`SymbolQuery::with_precision_floor_label`];
//! * limits default to the cap the corresponding verb already applies
//!   internally, and a caller-supplied limit outside `1..=MAX_LIMIT` is an
//!   error rather than a silent clamp or an empty answer;
//! * `impact` depth is capped at the hops the current implementation
//!   actually walks: one direct hop, plus one wider second hop.

use std::fmt;

use memnoth_codegraph::precision::Precision;
use serde::{Deserialize, Serialize};

use super::{MAX_EXPLORE_REFS, MAX_IMPACT_REFS, MAX_TEST_REFS};

/// Largest result limit a query may carry.
///
/// This is the largest scan cap the verbs in the parent module already use
/// (the test-path scan in `tests_for`); smaller per-verb caps are applied by
/// the corresponding `from_*` translation, not by this bound.
pub const MAX_LIMIT: usize = MAX_TEST_REFS;

/// Deepest `impact` traversal, in hops.
///
/// The current `impact` walks one direct hop and, at depth 2, one wider hop
/// through symbols declared in mentioning files. Anything deeper would be a
/// claim the store cannot back today, so it is refused here instead of
/// being carried into an engine that would have to guess at it.
pub const MAX_IMPACT_DEPTH: u32 = 2;

/// Declaration kinds the graph stores, as one closed set.
///
/// The member list is the set of kind labels `extract` writes. Two labels
/// name one concept across languages — `fn` (Rust) and `function` (the
/// script languages) — so both parse to [`SymbolKind::Function`], and
/// [`SymbolKind::matches_stored`] accepts either stored spelling. A label
/// outside the set is an error, never a filter that silently matches
/// nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    /// A callable declaration (`fn` / `function`).
    Function,
    /// A method declared inside a container.
    Method,
    /// A class declaration.
    Class,
    /// A struct declaration.
    Struct,
    /// An enum declaration.
    Enum,
    /// A trait declaration.
    Trait,
    /// An interface declaration.
    Interface,
    /// A type alias.
    Type,
    /// A constant declaration.
    Const,
    /// A static declaration.
    Static,
    /// An `impl` block header.
    Impl,
    /// A module declaration.
    Module,
}

impl SymbolKind {
    /// Parse a stored kind label, accepting the `fn` alias, surrounding
    /// whitespace and any letter case.
    pub fn parse(label: &str) -> Result<Self, QueryIrError> {
        let normalized = label.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "fn" | "function" => Ok(Self::Function),
            "method" => Ok(Self::Method),
            "class" => Ok(Self::Class),
            "struct" => Ok(Self::Struct),
            "enum" => Ok(Self::Enum),
            "trait" => Ok(Self::Trait),
            "interface" => Ok(Self::Interface),
            "type" => Ok(Self::Type),
            "const" => Ok(Self::Const),
            "static" => Ok(Self::Static),
            "impl" => Ok(Self::Impl),
            "module" => Ok(Self::Module),
            _ => Err(QueryIrError::UnknownSymbolKind { kind: normalized }),
        }
    }

    /// The stable label for display and serialisation.
    pub fn label(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Method => "method",
            Self::Class => "class",
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Trait => "trait",
            Self::Interface => "interface",
            Self::Type => "type",
            Self::Const => "const",
            Self::Static => "static",
            Self::Impl => "impl",
            Self::Module => "module",
        }
    }

    /// Whether this kind covers a kind label as stored in a graph row.
    ///
    /// [`SymbolKind::Function`] covers both stored spellings (`fn` and
    /// `function`); every other kind covers exactly its own label. The
    /// comparison is case-insensitive and ignores surrounding whitespace,
    /// matching [`SymbolKind::parse`].
    pub fn matches_stored(self, stored: &str) -> bool {
        let stored = stored.trim().to_ascii_lowercase();
        match self {
            Self::Function => stored == "fn" || stored == "function",
            _ => stored == self.label(),
        }
    }
}

impl fmt::Display for SymbolKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// What a query is about.
///
/// The three kinds are kept apart by type, not by convention: a file path
/// cannot be supplied where a symbol name is expected, which is the
/// confusion the stringly-typed verb arguments allowed. Existing verbs take
/// a symbol selector — possibly qualified, `Type::run` — so their
/// translations produce [`SymbolSubject::Symbol`]. The `Name` and `Path`
/// subjects exist for surfaces that can say what they mean; no current verb
/// argument can honestly produce them, so none of the translations invent
/// one by guessing at the shape of a string.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolSubject {
    /// A bare name, matched as a name with no claim about qualification.
    Name(String),
    /// A symbol selector: a possibly qualified name, optionally narrowed
    /// to one declaration kind.
    Symbol {
        /// Declared name, possibly qualified (`Type::run`).
        name: String,
        /// Declaration kind filter, when the caller named one.
        kind: Option<SymbolKind>,
    },
    /// A workspace-relative file path.
    Path(String),
}

impl SymbolSubject {
    /// A bare-name subject. Surrounding whitespace is trimmed; an empty
    /// name is refused.
    pub fn name(raw: &str) -> Result<Self, QueryIrError> {
        let name = non_empty(raw)?;
        Ok(Self::Name(name))
    }

    /// A symbol subject, with an optional declaration-kind filter given as
    /// a label. An unknown kind label is an error naming the label.
    pub fn symbol(raw: &str, kind: Option<&str>) -> Result<Self, QueryIrError> {
        let name = non_empty(raw)?;
        let kind = match kind {
            Some(label) => Some(SymbolKind::parse(label)?),
            None => None,
        };
        Ok(Self::Symbol { name, kind })
    }

    /// A file-path subject. The path is carried verbatim (trimmed); making
    /// it workspace-relative is the caller's job, exactly as the stored
    /// paths the graph carries are already relative.
    pub fn path(raw: &str) -> Result<Self, QueryIrError> {
        let path = non_empty(raw)?;
        Ok(Self::Path(path))
    }

    /// The subject text: the name for `Name`/`Symbol`, the path for `Path`.
    pub fn value(&self) -> &str {
        match self {
            Self::Name(name) | Self::Path(name) => name,
            Self::Symbol { name, .. } => name,
        }
    }

    /// The declaration-kind filter, when this subject carries one.
    pub fn kind(&self) -> Option<SymbolKind> {
        match self {
            Self::Symbol { kind, .. } => *kind,
            Self::Name(_) | Self::Path(_) => None,
        }
    }

    /// Re-check the invariants the constructors establish. Needed because
    /// the fields are public and a value can also arrive deserialised.
    fn validate(&self) -> Result<(), QueryIrError> {
        if self.value().trim().is_empty() {
            return Err(QueryIrError::EmptySubject);
        }
        Ok(())
    }
}

impl fmt::Display for SymbolSubject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => write!(f, "name:{name}"),
            Self::Symbol {
                name,
                kind: Some(kind),
            } => write!(f, "symbol:{name}(kind={kind})"),
            Self::Symbol { name, kind: None } => write!(f, "symbol:{name}"),
            Self::Path(path) => write!(f, "path:{path}"),
        }
    }
}

/// The question a query asks about its subject.
///
/// [`QueryOp::Explore`] is the one composite operation: it is the current
/// `explore` verb's bundle (definition, references, callers and callees in
/// one answer), kept as a single operation so the translation is lossless.
/// The engine slice decides how to expand it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryOp {
    /// Where the subject is declared.
    Definitions,
    /// Every mention of the subject.
    References,
    /// Functions that call the subject.
    Callers,
    /// Functions the subject calls.
    Callees,
    /// Blast radius: definitions, references and (at depth 2) one wider hop.
    Impact {
        /// Hops of references to follow, `1..=MAX_IMPACT_DEPTH`.
        depth: u32,
    },
    /// Tests that mention the subject.
    TestsFor,
    /// The composite explore bundle: definition, references, callers, callees.
    Explore,
}

impl QueryOp {
    /// An `impact` operation at a validated depth.
    pub fn impact(depth: u32) -> Result<Self, QueryIrError> {
        validate_depth(depth)?;
        Ok(Self::Impact { depth })
    }

    /// The traversal depth, for [`QueryOp::Impact`] only.
    pub fn impact_depth(self) -> Option<u32> {
        match self {
            Self::Impact { depth } => Some(depth),
            _ => None,
        }
    }

    /// Whether this is the `impact` operation.
    pub fn is_impact(self) -> bool {
        self.impact_depth().is_some()
    }

    /// Parse an operation label, accepting the verb spellings (`def`,
    /// `refs`, `tests-for`) alongside the canonical ones. `impact` parses
    /// at depth 1; depth is set with [`QueryOp::impact`] or a builder.
    pub fn parse(label: &str) -> Result<Self, QueryIrError> {
        let normalized = label.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "definitions" | "definition" | "def" => Ok(Self::Definitions),
            "references" | "reference" | "refs" | "ref" => Ok(Self::References),
            "callers" | "caller" => Ok(Self::Callers),
            "callees" | "callee" => Ok(Self::Callees),
            "impact" => Ok(Self::Impact { depth: 1 }),
            "tests_for" | "tests-for" | "tests" => Ok(Self::TestsFor),
            "explore" => Ok(Self::Explore),
            _ => Err(QueryIrError::UnknownOperation { op: normalized }),
        }
    }

    /// The stable label for display and serialisation.
    pub fn label(self) -> &'static str {
        match self {
            Self::Definitions => "definitions",
            Self::References => "references",
            Self::Callers => "callers",
            Self::Callees => "callees",
            Self::Impact { .. } => "impact",
            Self::TestsFor => "tests_for",
            Self::Explore => "explore",
        }
    }

    fn validate(&self) -> Result<(), QueryIrError> {
        if let Self::Impact { depth } = self {
            validate_depth(*depth)?;
        }
        Ok(())
    }
}

impl fmt::Display for QueryOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Impact { depth } => write!(f, "impact(depth={depth})"),
            op => f.write_str(op.label()),
        }
    }
}

/// One typed symbol query: an operation, a subject, a precision floor and
/// a result limit.
///
/// Construct through [`SymbolQuery::new`] or the `from_*` translations so
/// the invariants hold; call [`SymbolQuery::validate`] on any value built
/// by hand or received deserialised before handing it to an engine.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SymbolQuery {
    /// The question being asked.
    pub op: QueryOp,
    /// What the question is about.
    pub subject: SymbolSubject,
    /// The weakest evidence tier an answer may rest on. [`Precision::Lexical`]
    /// is the floor the current verbs honestly claim, and the default every
    /// translation sets; a higher floor is a fail-closed demand the engine
    /// slice must refuse when it cannot be met.
    pub min_precision: Precision,
    /// Maximum results to return, `1..=MAX_LIMIT`.
    pub limit: usize,
}

impl SymbolQuery {
    /// A query at the lexical precision floor — the tier the current verbs
    /// claim — with a validated limit.
    pub fn new(op: QueryOp, subject: SymbolSubject, limit: usize) -> Result<Self, QueryIrError> {
        let query = Self {
            op,
            subject,
            min_precision: Precision::Lexical,
            limit,
        };
        query.validate()?;
        Ok(query)
    }

    /// Raise (or lower) the precision floor.
    pub fn with_min_precision(mut self, min_precision: Precision) -> Self {
        self.min_precision = min_precision;
        self
    }

    /// Set the precision floor from a label (`lexical`, `tree-sitter`,
    /// `lsp`, in either tree-sitter spelling). An unknown label is an
    /// error naming it; no tier is guessed.
    pub fn with_precision_floor_label(mut self, label: &str) -> Result<Self, QueryIrError> {
        self.min_precision =
            Precision::parse(label).ok_or_else(|| QueryIrError::UnknownPrecision {
                label: label.trim().to_string(),
            })?;
        Ok(self)
    }

    /// Replace the result limit, under the same bounds as construction.
    pub fn with_limit(mut self, limit: usize) -> Result<Self, QueryIrError> {
        validate_limit(limit)?;
        self.limit = limit;
        Ok(self)
    }

    /// Re-check every invariant: non-empty subject, limit in bounds, and a
    /// legal `impact` depth when the operation carries one.
    pub fn validate(&self) -> Result<(), QueryIrError> {
        self.subject.validate()?;
        self.op.validate()?;
        validate_limit(self.limit)
    }

    /// `kg explore` arguments: a symbol and nothing else. The limit is the
    /// per-list cap `explore` already applies internally.
    pub fn from_explore(symbol: &str) -> Result<Self, QueryIrError> {
        Self::new(
            QueryOp::Explore,
            SymbolSubject::symbol(symbol, None)?,
            MAX_EXPLORE_REFS,
        )
    }

    /// `kg def` arguments: a symbol and nothing else. A definition answer
    /// carries one declaration, so the limit is 1.
    pub fn from_def(symbol: &str) -> Result<Self, QueryIrError> {
        Self::new(
            QueryOp::Definitions,
            SymbolSubject::symbol(symbol, None)?,
            1,
        )
    }

    /// `kg refs` arguments: a symbol and its `--limit`.
    pub fn from_refs(symbol: &str, limit: usize) -> Result<Self, QueryIrError> {
        Self::new(
            QueryOp::References,
            SymbolSubject::symbol(symbol, None)?,
            limit,
        )
    }

    /// `kg callers` arguments: a symbol and its `--limit`.
    pub fn from_callers(symbol: &str, limit: usize) -> Result<Self, QueryIrError> {
        Self::new(
            QueryOp::Callers,
            SymbolSubject::symbol(symbol, None)?,
            limit,
        )
    }

    /// `kg callees` arguments: a symbol and its `--limit`.
    pub fn from_callees(symbol: &str, limit: usize) -> Result<Self, QueryIrError> {
        Self::new(
            QueryOp::Callees,
            SymbolSubject::symbol(symbol, None)?,
            limit,
        )
    }

    /// `kg impact` arguments: a symbol and its `--depth`. The limit is the
    /// reference cap `impact` already applies internally.
    pub fn from_impact(symbol: &str, depth: u32) -> Result<Self, QueryIrError> {
        Self::new(
            QueryOp::impact(depth)?,
            SymbolSubject::symbol(symbol, None)?,
            MAX_IMPACT_REFS,
        )
    }

    /// `kg tests-for` arguments: a symbol and nothing else. The limit is
    /// the mention-path scan cap `tests_for` already applies internally.
    pub fn from_tests_for(symbol: &str) -> Result<Self, QueryIrError> {
        Self::new(
            QueryOp::TestsFor,
            SymbolSubject::symbol(symbol, None)?,
            MAX_TEST_REFS,
        )
    }
}

impl fmt::Display for SymbolQuery {
    /// One line naming the whole query: operation, subject, limit and
    /// floor. This is the explain-shaped rendering a surface can print
    /// verbatim, and the tests pin its exact form.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {} limit={} min_precision={}",
            self.op,
            self.subject,
            self.limit,
            self.min_precision.label()
        )
    }
}

/// Why a query could not be built. Each variant names the offending input
/// so a surface can print the refusal next to what the caller sent.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum QueryIrError {
    /// The subject text was empty or all whitespace.
    EmptySubject,
    /// A declaration-kind label outside the stored set.
    UnknownSymbolKind {
        /// The label as normalised (trimmed, lower-cased).
        kind: String,
    },
    /// An operation label with no matching operation.
    UnknownOperation {
        /// The label as normalised (trimmed, lower-cased).
        op: String,
    },
    /// A precision label naming no known tier.
    UnknownPrecision {
        /// The label as sent, trimmed.
        label: String,
    },
    /// A limit of zero asks for an answer that cannot be told apart from
    /// a refusal, so it is refused on its own.
    ZeroLimit,
    /// A limit above the largest cap the verbs already apply.
    LimitTooLarge {
        /// The limit that was asked for.
        limit: usize,
        /// The largest limit a query may carry.
        max: usize,
    },
    /// An `impact` depth the current traversal cannot honour.
    InvalidDepth {
        /// The depth that was asked for.
        depth: u32,
        /// The deepest legal depth.
        max: u32,
    },
}

impl fmt::Display for QueryIrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptySubject => write!(f, "the symbol name is empty"),
            Self::UnknownSymbolKind { kind } => {
                write!(f, "unknown symbol kind '{kind}'")
            }
            Self::UnknownOperation { op } => write!(f, "unknown operation '{op}'"),
            Self::UnknownPrecision { label } => {
                write!(f, "unknown precision '{label}'")
            }
            Self::ZeroLimit => write!(f, "the limit is zero"),
            Self::LimitTooLarge { limit, max } => {
                write!(f, "the limit {limit} exceeds the maximum {max}")
            }
            Self::InvalidDepth { depth, max } => {
                write!(f, "the depth {depth} is outside 1..={max}")
            }
        }
    }
}

impl std::error::Error for QueryIrError {}

/// Trim a subject part and refuse the empty result: every verb in the
/// parent module rejects an empty symbol the same way (`bail!` on
/// `symbol.trim().is_empty()`), and the IR keeps that refusal at build
/// time instead of letting an empty subject reach an engine.
fn non_empty(raw: &str) -> Result<String, QueryIrError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(QueryIrError::EmptySubject);
    }
    Ok(trimmed.to_string())
}

fn validate_limit(limit: usize) -> Result<(), QueryIrError> {
    if limit == 0 {
        return Err(QueryIrError::ZeroLimit);
    }
    if limit > MAX_LIMIT {
        return Err(QueryIrError::LimitTooLarge {
            limit,
            max: MAX_LIMIT,
        });
    }
    Ok(())
}

fn validate_depth(depth: u32) -> Result<(), QueryIrError> {
    if depth == 0 || depth > MAX_IMPACT_DEPTH {
        return Err(QueryIrError::InvalidDepth {
            depth,
            max: MAX_IMPACT_DEPTH,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The translation table: every existing verb shape, the query it must
    /// become, and the cap the verb already applies internally.
    #[test]
    fn existing_verbs_translate_to_the_same_query() {
        let cases: Vec<(Result<SymbolQuery, QueryIrError>, QueryOp, &str, usize)> = vec![
            (
                SymbolQuery::from_explore("open_vault"),
                QueryOp::Explore,
                "open_vault",
                MAX_EXPLORE_REFS,
            ),
            (
                SymbolQuery::from_def("Type::run"),
                QueryOp::Definitions,
                "Type::run",
                1,
            ),
            (
                SymbolQuery::from_refs("open_vault", 100),
                QueryOp::References,
                "open_vault",
                100,
            ),
            (
                SymbolQuery::from_callers("open_vault", 50),
                QueryOp::Callers,
                "open_vault",
                50,
            ),
            (
                SymbolQuery::from_callees("open_vault", 50),
                QueryOp::Callees,
                "open_vault",
                50,
            ),
            (
                SymbolQuery::from_impact("open_vault", 1),
                QueryOp::Impact { depth: 1 },
                "open_vault",
                MAX_IMPACT_REFS,
            ),
            (
                SymbolQuery::from_impact("open_vault", 2),
                QueryOp::Impact { depth: 2 },
                "open_vault",
                MAX_IMPACT_REFS,
            ),
            (
                SymbolQuery::from_tests_for("open_vault"),
                QueryOp::TestsFor,
                "open_vault",
                MAX_TEST_REFS,
            ),
        ];

        for (built, op, subject, limit) in cases {
            let query = built.expect("translation must succeed");
            assert_eq!(query.op, op, "{query:?}");
            assert_eq!(
                query.subject,
                SymbolSubject::Symbol {
                    name: subject.to_string(),
                    kind: None,
                },
                "{query:?}"
            );
            assert_eq!(query.limit, limit, "{query:?}");
            // The current verbs rest on name matches, so a translation
            // claims exactly that tier — never more.
            assert_eq!(query.min_precision, Precision::Lexical, "{query:?}");
            assert!(query.validate().is_ok(), "{query:?}");
        }
    }

    #[test]
    fn translation_trims_the_symbol_like_the_verbs_do() {
        let query = SymbolQuery::from_callers("  open_vault  ", 50).unwrap();
        assert_eq!(query.subject.value(), "open_vault");
    }

    #[test]
    fn subject_kinds_are_kept_apart_by_type() {
        let name = SymbolSubject::name("run").unwrap();
        let symbol = SymbolSubject::symbol("Type::run", Some("fn")).unwrap();
        let path = SymbolSubject::path("src/main.rs").unwrap();

        assert_eq!(name.value(), "run");
        assert_eq!(name.kind(), None);
        assert_eq!(symbol.value(), "Type::run");
        assert_eq!(symbol.kind(), Some(SymbolKind::Function));
        assert_eq!(path.value(), "src/main.rs");
        assert_eq!(path.kind(), None);

        assert_eq!(name.to_string(), "name:run");
        assert_eq!(symbol.to_string(), "symbol:Type::run(kind=function)");
        assert_eq!(path.to_string(), "path:src/main.rs");

        // The path subject cannot be built from an empty string, and a
        // symbol subject without a kind renders without the filter.
        assert_eq!(
            SymbolSubject::symbol("run", None).unwrap().to_string(),
            "symbol:run"
        );
    }

    #[test]
    fn unknown_symbol_kind_is_refused_by_name() {
        assert_eq!(
            SymbolKind::parse("bogus_kind"),
            Err(QueryIrError::UnknownSymbolKind {
                kind: "bogus_kind".to_string(),
            })
        );
        assert_eq!(
            SymbolSubject::symbol("run", Some("Bogus")),
            Err(QueryIrError::UnknownSymbolKind {
                kind: "bogus".to_string(),
            })
        );
        assert_eq!(
            SymbolSubject::symbol("run", Some("")),
            Err(QueryIrError::UnknownSymbolKind {
                kind: String::new(),
            })
        );

        let error = SymbolKind::parse("bogus_kind").unwrap_err();
        assert_eq!(error.to_string(), "unknown symbol kind 'bogus_kind'");
    }

    #[test]
    fn both_function_spellings_parse_to_one_kind() {
        for label in ["fn", "function", "Function", " FN "] {
            assert_eq!(
                SymbolKind::parse(label),
                Ok(SymbolKind::Function),
                "{label:?}"
            );
        }
        assert!(SymbolKind::Function.matches_stored("fn"));
        assert!(SymbolKind::Function.matches_stored("function"));
        assert!(!SymbolKind::Function.matches_stored("method"));
        assert!(SymbolKind::Struct.matches_stored("struct"));
        assert!(!SymbolKind::Struct.matches_stored("function"));
    }

    #[test]
    fn every_stored_kind_round_trips_through_its_label() {
        for kind in [
            SymbolKind::Method,
            SymbolKind::Class,
            SymbolKind::Struct,
            SymbolKind::Enum,
            SymbolKind::Trait,
            SymbolKind::Interface,
            SymbolKind::Type,
            SymbolKind::Const,
            SymbolKind::Static,
            SymbolKind::Impl,
            SymbolKind::Module,
        ] {
            assert_eq!(
                SymbolKind::parse(kind.label()),
                Ok(kind),
                "{}",
                kind.label()
            );
            assert!(kind.matches_stored(kind.label()), "{}", kind.label());
        }
    }

    #[test]
    fn bad_limits_are_refused_at_the_boundaries() {
        assert_eq!(
            SymbolQuery::from_callers("run", 0),
            Err(QueryIrError::ZeroLimit)
        );
        assert_eq!(
            SymbolQuery::from_refs("run", MAX_LIMIT + 1),
            Err(QueryIrError::LimitTooLarge {
                limit: MAX_LIMIT + 1,
                max: MAX_LIMIT,
            })
        );
        // Both ends of the legal range are accepted.
        assert!(SymbolQuery::from_callers("run", 1).is_ok());
        assert!(SymbolQuery::from_callees("run", MAX_LIMIT).is_ok());

        let query = SymbolQuery::from_refs("run", 10).unwrap();
        assert_eq!(query.clone().with_limit(0), Err(QueryIrError::ZeroLimit));
        assert!(query.with_limit(MAX_LIMIT).is_ok());
    }

    #[test]
    fn bad_depths_are_refused() {
        for depth in [0, MAX_IMPACT_DEPTH + 1, u32::MAX] {
            assert_eq!(
                SymbolQuery::from_impact("run", depth),
                Err(QueryIrError::InvalidDepth {
                    depth,
                    max: MAX_IMPACT_DEPTH,
                }),
                "depth {depth}"
            );
            assert_eq!(
                QueryOp::impact(depth),
                Err(QueryIrError::InvalidDepth {
                    depth,
                    max: MAX_IMPACT_DEPTH,
                }),
                "depth {depth}"
            );
        }
        assert_eq!(QueryOp::impact(1), Ok(QueryOp::Impact { depth: 1 }));
        assert_eq!(QueryOp::impact(2), Ok(QueryOp::Impact { depth: 2 }));
    }

    #[test]
    fn empty_subjects_are_refused_however_they_arrive() {
        for raw in ["", "   ", "\t\n"] {
            assert_eq!(
                SymbolQuery::from_explore(raw),
                Err(QueryIrError::EmptySubject),
                "{raw:?}"
            );
            assert_eq!(SymbolSubject::name(raw), Err(QueryIrError::EmptySubject));
            assert_eq!(SymbolSubject::path(raw), Err(QueryIrError::EmptySubject));
            assert_eq!(
                SymbolSubject::symbol(raw, None),
                Err(QueryIrError::EmptySubject)
            );
        }
    }

    #[test]
    fn precision_floor_defaults_to_lexical_and_parses_by_label() {
        let query = SymbolQuery::from_callers("run", 50).unwrap();
        assert_eq!(query.min_precision, Precision::Lexical);

        let floored = query
            .clone()
            .with_precision_floor_label("tree-sitter")
            .unwrap();
        assert_eq!(floored.min_precision, Precision::TreeSitter);

        // The underscore spelling is the same tier, as `Precision::parse`
        // already accepts it on the wire.
        let floored = query
            .clone()
            .with_precision_floor_label("tree_sitter")
            .unwrap();
        assert_eq!(floored.min_precision, Precision::TreeSitter);

        let floored = query.with_precision_floor_label("lsp").unwrap();
        assert_eq!(floored.min_precision, Precision::Lsp);

        // A tier this build's precision model does not have is refused by
        // name, never mapped onto the nearest tier it does have.
        assert_eq!(
            SymbolQuery::from_callers("run", 50)
                .unwrap()
                .with_precision_floor_label("quantum"),
            Err(QueryIrError::UnknownPrecision {
                label: "quantum".to_string(),
            })
        );
    }

    #[test]
    fn validate_catches_what_the_constructors_cannot_build() {
        let zero_limit = SymbolQuery {
            op: QueryOp::Callers,
            subject: SymbolSubject::Name("run".to_string()),
            min_precision: Precision::Lexical,
            limit: 0,
        };
        assert_eq!(zero_limit.validate(), Err(QueryIrError::ZeroLimit));

        let deep_impact = SymbolQuery {
            op: QueryOp::Impact { depth: 9 },
            subject: SymbolSubject::Name("run".to_string()),
            min_precision: Precision::Lexical,
            limit: 10,
        };
        assert_eq!(
            deep_impact.validate(),
            Err(QueryIrError::InvalidDepth {
                depth: 9,
                max: MAX_IMPACT_DEPTH,
            })
        );

        let empty_subject = SymbolQuery {
            op: QueryOp::Callers,
            subject: SymbolSubject::Name("  ".to_string()),
            min_precision: Precision::Lexical,
            limit: 10,
        };
        assert_eq!(empty_subject.validate(), Err(QueryIrError::EmptySubject));
    }

    #[test]
    fn operation_labels_parse_and_refuse_unknowns() {
        assert_eq!(QueryOp::parse("def"), Ok(QueryOp::Definitions));
        assert_eq!(QueryOp::parse("refs"), Ok(QueryOp::References));
        assert_eq!(QueryOp::parse("callers"), Ok(QueryOp::Callers));
        assert_eq!(QueryOp::parse("callees"), Ok(QueryOp::Callees));
        assert_eq!(QueryOp::parse("impact"), Ok(QueryOp::Impact { depth: 1 }));
        assert_eq!(QueryOp::parse("tests-for"), Ok(QueryOp::TestsFor));
        assert_eq!(QueryOp::parse("explore"), Ok(QueryOp::Explore));
        assert_eq!(
            QueryOp::parse("explode"),
            Err(QueryIrError::UnknownOperation {
                op: "explode".to_string(),
            })
        );

        assert!(QueryOp::Impact { depth: 2 }.is_impact());
        assert_eq!(QueryOp::Impact { depth: 2 }.impact_depth(), Some(2));
        assert_eq!(QueryOp::Callers.impact_depth(), None);
        assert_eq!(QueryOp::Impact { depth: 2 }.to_string(), "impact(depth=2)");
        assert_eq!(QueryOp::TestsFor.to_string(), "tests_for");
    }

    #[test]
    fn display_names_the_whole_query_and_debug_carries_the_parts() {
        let query = SymbolQuery::from_callers("open_vault", 50).unwrap();
        assert_eq!(
            query.to_string(),
            "callers symbol:open_vault limit=50 min_precision=lexical"
        );

        let query = SymbolQuery::from_impact("open_vault", 2)
            .unwrap()
            .with_precision_floor_label("tree-sitter")
            .unwrap();
        assert_eq!(
            query.to_string(),
            "impact(depth=2) symbol:open_vault limit=500 min_precision=tree-sitter"
        );

        let debug = format!("{:?}", SymbolQuery::from_tests_for("run").unwrap());
        assert!(debug.contains("TestsFor"), "{debug}");
        assert!(debug.contains("\"run\""), "{debug}");
        assert!(debug.contains("Lexical"), "{debug}");
    }

    #[test]
    fn error_messages_name_the_offending_input() {
        assert_eq!(
            QueryIrError::EmptySubject.to_string(),
            "the symbol name is empty"
        );
        assert_eq!(QueryIrError::ZeroLimit.to_string(), "the limit is zero");
        assert_eq!(
            QueryIrError::LimitTooLarge {
                limit: 99,
                max: MAX_LIMIT,
            }
            .to_string(),
            format!("the limit 99 exceeds the maximum {MAX_LIMIT}")
        );
        assert_eq!(
            QueryIrError::InvalidDepth {
                depth: 0,
                max: MAX_IMPACT_DEPTH,
            }
            .to_string(),
            "the depth 0 is outside 1..=2"
        );
        assert_eq!(
            QueryIrError::UnknownPrecision {
                label: "quantum".to_string(),
            }
            .to_string(),
            "unknown precision 'quantum'"
        );
        assert_eq!(
            QueryIrError::UnknownOperation {
                op: "explode".to_string(),
            }
            .to_string(),
            "unknown operation 'explode'"
        );
    }
}
