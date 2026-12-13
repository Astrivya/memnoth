//! Typed symbol queries: the intermediate representation and the pure
//! translation from the existing `kg` verb arguments into it.
//!
//! This slice is types, translation, lowering and plan rendering only.
//! Nothing here opens the graph, runs a query, or adds a CLI or MCP
//! spelling; the execution engine and the surface are a later slice —
//! [`lower`] is still only a translation, from IR to an ordered retrieval
//! plan. What this module fixes now is the shape every surface will share, so
//! a name, a qualified symbol and a file path can never again be passed
//! through one `String` argument and confused for one another at the call site.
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
//!   actually walks: one direct hop, plus one wider second hop;
//! * [`lower`] turns IR into an ordered [`RetrievalPlan`] of steps,
//!   expanding the composite `explore` into its constituent steps in
//!   place; running those steps is the engine slice, not this one.
//! * [`render_plan_text`] renders a plan as numbered plain-text lines a
//!   surface can print verbatim; it runs nothing.
//! * [`summarize_plan`] counts a plan's steps per [`PlanStepKind`] in the
//!   variant declaration order, omitting kinds with no steps, and
//!   [`plan_step_count`] is the total step count; both are pure.
//! * [`step_labels`] pairs every [`PlanStepKind`] with the label
//!   [`render_plan_text`] prints, in declaration order, so a surface never
//!   keeps a second label mapping; it is pure.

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
    /// Lowering was asked to plan an IR carrying no queries.
    EmptyQueries,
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
            Self::EmptyQueries => write!(f, "the query IR is empty"),
        }
    }
}

impl std::error::Error for QueryIrError {}

/// One retrieval step kind in a [`RetrievalPlan`]: the lowered form of a
/// [`QueryOp`].
///
/// There is deliberately no `Explore` variant: that operation is the
/// composite bundle, and lowering expands it into its constituent steps
/// (see [`lower`]) rather than carrying a step kind no executor could run
/// as a single step. Every other operation maps onto exactly one variant,
/// and [`PlanStepKind::Impact`] keeps the validated depth it was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStepKind {
    /// Where the subject is declared ([`QueryOp::Definitions`]).
    Definitions,
    /// Every mention of the subject ([`QueryOp::References`]).
    References,
    /// Functions that call the subject ([`QueryOp::Callers`]).
    Callers,
    /// Functions the subject calls ([`QueryOp::Callees`]).
    Callees,
    /// Blast radius at the stated depth ([`QueryOp::Impact`]).
    Impact {
        /// Hops of references to follow, `1..=MAX_IMPACT_DEPTH`.
        depth: u32,
    },
    /// Tests that mention the subject ([`QueryOp::TestsFor`]).
    TestsFor,
}

impl PlanStepKind {
    /// The stable label for display and serialisation.
    pub fn label(self) -> &'static str {
        match self {
            Self::Definitions => "definitions",
            Self::References => "references",
            Self::Callers => "callers",
            Self::Callees => "callees",
            Self::Impact { .. } => "impact",
            Self::TestsFor => "tests_for",
        }
    }
}

impl fmt::Display for PlanStepKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Impact { depth } => write!(f, "impact(depth={depth})"),
            kind => f.write_str(kind.label()),
        }
    }
}

/// One step of a [`RetrievalPlan`]: a kind and the source references it
/// starts from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PlanStep {
    /// What this step asks for.
    pub kind: PlanStepKind,
    /// Where the step starts: the originating query's subject, in its
    /// [`fmt::Display`] form (`symbol:Type::run(kind=function)`,
    /// `name:run`, `path:src/main.rs`), so the subject kind and any
    /// declaration-kind filter survive lowering.
    pub source_refs: Vec<String>,
}

/// A retrieval plan: the ordered steps an executor runs for a set of
/// queries.
///
/// Produced by [`lower`], which never returns an empty one: an empty IR
/// is an error there, so a plan with no steps cannot be mistaken for a
/// plan that found nothing.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RetrievalPlan {
    /// Steps in the order they must run.
    pub steps: Vec<PlanStep>,
}

/// Lower query IR into a retrieval plan. Pure: no graph is opened, nothing
/// is executed, and the input is not mutated.
///
/// Mapping, per query, in input order:
///
/// | [`QueryOp`] | [`PlanStepKind`] steps |
/// | --- | --- |
/// | `Definitions` | `Definitions` |
/// | `References` | `References` |
/// | `Callers` | `Callers` |
/// | `Callees` | `Callees` |
/// | `Impact { depth }` | `Impact { depth }` |
/// | `TestsFor` | `TestsFor` |
/// | `Explore` | `Definitions`, `References`, `Callers`, `Callees` |
///
/// `Explore` expands in place into the bundle its documentation names —
/// definition, references, callers, callees — so a plan never contains a
/// composite step. Every step lowered from one query carries that query's
/// subject as its single source reference, in the subject's `Display`
/// form.
///
/// An empty `ir` is refused with [`QueryIrError::EmptyQueries`] rather
/// than lowered to an empty plan. Each query is also re-validated, so a
/// hand-built or deserialised query that breaks an invariant fails
/// lowering with the same typed error construction would have raised.
/// Limit and precision floor stay on the query; they are not step data.
pub fn lower(ir: &[SymbolQuery]) -> Result<RetrievalPlan, QueryIrError> {
    if ir.is_empty() {
        return Err(QueryIrError::EmptyQueries);
    }
    let mut steps = Vec::new();
    for query in ir {
        query.validate()?;
        let source_refs = vec![query.subject.to_string()];
        let kinds = match query.op {
            QueryOp::Definitions => vec![PlanStepKind::Definitions],
            QueryOp::References => vec![PlanStepKind::References],
            QueryOp::Callers => vec![PlanStepKind::Callers],
            QueryOp::Callees => vec![PlanStepKind::Callees],
            QueryOp::Impact { depth } => vec![PlanStepKind::Impact { depth }],
            QueryOp::TestsFor => vec![PlanStepKind::TestsFor],
            QueryOp::Explore => vec![
                PlanStepKind::Definitions,
                PlanStepKind::References,
                PlanStepKind::Callers,
                PlanStepKind::Callees,
            ],
        };
        steps.extend(kinds.into_iter().map(|kind| PlanStep {
            kind,
            source_refs: source_refs.clone(),
        }));
    }
    Ok(RetrievalPlan { steps })
}

/// Render a plan as numbered plain-text lines, one per step in plan order:
/// `1. definitions symbol:run`. The kind comes from
/// [`PlanStepKind::label`] (so an `impact` step renders as `impact`, without
/// its depth), and a step's source references are joined with `, `. Lines
/// are joined with `\n` and there is no trailing newline; a step carrying
/// no source references renders as just its number and kind.
///
/// A plan with no steps renders as the single line `no steps`. [`lower`]
/// never returns such a plan — it refuses an empty IR — so only a
/// hand-built or deserialised plan reaches that case. Pure: nothing is
/// executed and the plan is not mutated.
pub fn render_plan_text(plan: &RetrievalPlan) -> String {
    if plan.steps.is_empty() {
        return "no steps".to_string();
    }
    plan.steps
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let source_refs = step.source_refs.join(", ");
            if source_refs.is_empty() {
                format!("{}. {}", index + 1, step.kind.label())
            } else {
                format!("{}. {} {}", index + 1, step.kind.label(), source_refs)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Count a plan's steps per kind, in [`PlanStepKind`] variant declaration
/// order, omitting kinds with no steps.
///
/// The order is the order the variants are declared in this file —
/// `Definitions`, `References`, `Callers`, `Callees`, `Impact`, `TestsFor` —
/// not the order the steps appear in the plan. [`QueryOp::Explore`] expands
/// into four of those kinds, so an explored plan counts once in each.
///
/// `Impact` is a single bucket: its depth is not a separate kind, so every
/// impact step folds into one entry whatever depth it carries. The returned
/// key uses depth 1 as a canonical representative — depth is deliberately
/// not part of the grouping, and the key does not report the depths present.
/// [`PlanStepKind::label`] renders that key as `impact` either way.
///
/// Pure: nothing is executed and the plan is not mutated. The counts always
/// sum to [`plan_step_count`].
pub fn summarize_plan(plan: &RetrievalPlan) -> Vec<(PlanStepKind, usize)> {
    let mut definitions = 0;
    let mut references = 0;
    let mut callers = 0;
    let mut callees = 0;
    let mut impacts = 0;
    let mut tests_for = 0;
    for step in &plan.steps {
        match step.kind {
            PlanStepKind::Definitions => definitions += 1,
            PlanStepKind::References => references += 1,
            PlanStepKind::Callers => callers += 1,
            PlanStepKind::Callees => callees += 1,
            PlanStepKind::Impact { .. } => impacts += 1,
            PlanStepKind::TestsFor => tests_for += 1,
        }
    }
    [
        (PlanStepKind::Definitions, definitions),
        (PlanStepKind::References, references),
        (PlanStepKind::Callers, callers),
        (PlanStepKind::Callees, callees),
        (PlanStepKind::Impact { depth: 1 }, impacts),
        (PlanStepKind::TestsFor, tests_for),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .collect()
}

/// The total number of steps in a plan.
///
/// This is the length of [`RetrievalPlan::steps`] and equals the sum of the
/// counts in [`summarize_plan`]. Pure: nothing is executed and the plan is
/// not mutated.
pub fn plan_step_count(plan: &RetrievalPlan) -> usize {
    plan.steps.len()
}

/// Every step kind with the label [`render_plan_text`] prints, in
/// [`PlanStepKind`] declaration order.
///
/// The label is [`PlanStepKind::label`] — the same spelling rendering uses —
/// so a surface can enumerate all kinds and know the text each renders as
/// without keeping a second mapping in sync. `Impact` appears once with
/// depth 1 as its canonical representative: depth is deliberately not part
/// of a label, just as it is not part of a [`summarize_plan`] bucket.
///
/// Pure: nothing is executed and nothing is mutated.
pub fn step_labels() -> Vec<(&'static str, PlanStepKind)> {
    vec![
        (PlanStepKind::Definitions.label(), PlanStepKind::Definitions),
        (PlanStepKind::References.label(), PlanStepKind::References),
        (PlanStepKind::Callers.label(), PlanStepKind::Callers),
        (PlanStepKind::Callees.label(), PlanStepKind::Callees),
        (
            PlanStepKind::Impact { depth: 1 }.label(),
            PlanStepKind::Impact { depth: 1 },
        ),
        (PlanStepKind::TestsFor.label(), PlanStepKind::TestsFor),
    ]
}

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

    fn step(kind: PlanStepKind, source_ref: &str) -> PlanStep {
        PlanStep {
            kind,
            source_refs: vec![source_ref.to_string()],
        }
    }

    /// The lowering table: every operation maps to its step kind(s), and
    /// the composite expands in the order its documentation names.
    #[test]
    fn lower_maps_each_operation_to_its_steps() {
        let cases: Vec<(SymbolQuery, Vec<PlanStepKind>)> = vec![
            (
                SymbolQuery::from_def("run").unwrap(),
                vec![PlanStepKind::Definitions],
            ),
            (
                SymbolQuery::from_refs("run", 10).unwrap(),
                vec![PlanStepKind::References],
            ),
            (
                SymbolQuery::from_callers("run", 10).unwrap(),
                vec![PlanStepKind::Callers],
            ),
            (
                SymbolQuery::from_callees("run", 10).unwrap(),
                vec![PlanStepKind::Callees],
            ),
            (
                SymbolQuery::from_impact("run", 1).unwrap(),
                vec![PlanStepKind::Impact { depth: 1 }],
            ),
            (
                SymbolQuery::from_impact("run", 2).unwrap(),
                vec![PlanStepKind::Impact { depth: 2 }],
            ),
            (
                SymbolQuery::from_tests_for("run").unwrap(),
                vec![PlanStepKind::TestsFor],
            ),
            (
                SymbolQuery::from_explore("run").unwrap(),
                vec![
                    PlanStepKind::Definitions,
                    PlanStepKind::References,
                    PlanStepKind::Callers,
                    PlanStepKind::Callees,
                ],
            ),
        ];

        for (query, kinds) in cases {
            let expected: Vec<PlanStep> =
                kinds.iter().map(|kind| step(*kind, "symbol:run")).collect();
            assert_eq!(lower(&[query]), Ok(RetrievalPlan { steps: expected }));
        }
    }

    #[test]
    fn lower_preserves_input_order_and_expands_explore_in_place() {
        let ir = [
            SymbolQuery::from_callees("alpha", 10).unwrap(),
            SymbolQuery::from_explore("beta").unwrap(),
            SymbolQuery::from_tests_for("gamma").unwrap(),
        ];
        assert_eq!(
            lower(&ir),
            Ok(RetrievalPlan {
                steps: vec![
                    step(PlanStepKind::Callees, "symbol:alpha"),
                    step(PlanStepKind::Definitions, "symbol:beta"),
                    step(PlanStepKind::References, "symbol:beta"),
                    step(PlanStepKind::Callers, "symbol:beta"),
                    step(PlanStepKind::Callees, "symbol:beta"),
                    step(PlanStepKind::TestsFor, "symbol:gamma"),
                ],
            })
        );
    }

    #[test]
    fn lower_carries_each_subject_kind_into_the_source_refs() {
        let cases = [
            (
                SymbolQuery::new(QueryOp::Callers, SymbolSubject::name("run").unwrap(), 10)
                    .unwrap(),
                "name:run",
            ),
            (
                SymbolQuery::new(
                    QueryOp::Definitions,
                    SymbolSubject::symbol("Type::run", Some("fn")).unwrap(),
                    1,
                )
                .unwrap(),
                "symbol:Type::run(kind=function)",
            ),
            (
                SymbolQuery::new(
                    QueryOp::References,
                    SymbolSubject::path("src/main.rs").unwrap(),
                    10,
                )
                .unwrap(),
                "path:src/main.rs",
            ),
        ];
        for (query, source_ref) in cases {
            let plan = lower(&[query]).unwrap();
            assert_eq!(plan.steps.len(), 1);
            assert_eq!(plan.steps[0].source_refs, vec![source_ref.to_string()]);
        }
    }

    #[test]
    fn plan_step_kind_labels_match_the_operation_labels() {
        let cases = [
            (PlanStepKind::Definitions, "definitions"),
            (PlanStepKind::References, "references"),
            (PlanStepKind::Callers, "callers"),
            (PlanStepKind::Callees, "callees"),
            (PlanStepKind::TestsFor, "tests_for"),
        ];
        for (kind, label) in cases {
            assert_eq!(kind.label(), label);
            assert_eq!(kind.to_string(), label);
        }
        assert_eq!(PlanStepKind::Impact { depth: 2 }.label(), "impact");
        assert_eq!(
            PlanStepKind::Impact { depth: 2 }.to_string(),
            "impact(depth=2)"
        );
    }

    #[test]
    fn lower_refuses_an_empty_ir_instead_of_returning_an_empty_plan() {
        assert_eq!(lower(&[]), Err(QueryIrError::EmptyQueries));
        assert_eq!(
            QueryIrError::EmptyQueries.to_string(),
            "the query IR is empty"
        );
    }

    #[test]
    fn lower_refuses_a_query_that_breaks_the_invariants() {
        let deep_impact = SymbolQuery {
            op: QueryOp::Impact { depth: 9 },
            subject: SymbolSubject::Name("run".to_string()),
            min_precision: Precision::Lexical,
            limit: 10,
        };
        assert_eq!(
            lower(&[deep_impact]),
            Err(QueryIrError::InvalidDepth {
                depth: 9,
                max: MAX_IMPACT_DEPTH,
            })
        );

        let zero_limit = SymbolQuery {
            op: QueryOp::Callers,
            subject: SymbolSubject::Name("run".to_string()),
            min_precision: Precision::Lexical,
            limit: 0,
        };
        assert_eq!(lower(&[zero_limit]), Err(QueryIrError::ZeroLimit));

        let empty_subject = SymbolQuery {
            op: QueryOp::Callers,
            subject: SymbolSubject::Name("  ".to_string()),
            min_precision: Precision::Lexical,
            limit: 10,
        };
        assert_eq!(lower(&[empty_subject]), Err(QueryIrError::EmptySubject));
    }

    #[test]
    fn render_plan_text_numbers_each_step_and_joins_its_source_refs() {
        let plan = RetrievalPlan {
            steps: vec![
                PlanStep {
                    kind: PlanStepKind::Definitions,
                    source_refs: vec![
                        "symbol:Type::run(kind=function)".to_string(),
                        "name:run".to_string(),
                    ],
                },
                step(PlanStepKind::Impact { depth: 2 }, "symbol:open_vault"),
                step(PlanStepKind::TestsFor, "path:src/main.rs"),
                PlanStep {
                    kind: PlanStepKind::Callers,
                    source_refs: vec![],
                },
            ],
        };
        // The kind is the `label()` spelling, so the impact step carries
        // no depth; the last step has no source references to print.
        assert_eq!(
            render_plan_text(&plan),
            "1. definitions symbol:Type::run(kind=function), name:run\n\
             2. impact symbol:open_vault\n\
             3. tests_for path:src/main.rs\n\
             4. callers"
        );
    }

    #[test]
    fn render_plan_text_renders_an_explore_expanded_plan_in_order() {
        let plan = lower(&[SymbolQuery::from_explore("beta").unwrap()]).unwrap();
        assert_eq!(
            render_plan_text(&plan),
            "1. definitions symbol:beta\n\
             2. references symbol:beta\n\
             3. callers symbol:beta\n\
             4. callees symbol:beta"
        );
    }

    #[test]
    fn render_plan_text_renders_a_hand_built_empty_plan_as_no_steps() {
        // `lower` refuses an empty IR, so this plan can only be built by
        // hand (or deserialised); rendering still says so in one line.
        let plan = RetrievalPlan { steps: vec![] };
        assert_eq!(render_plan_text(&plan), "no steps");
    }

    #[test]
    fn step_labels_match_render_plan_text_for_every_kind() {
        let labels = step_labels();
        // One entry per kind, in declaration order.
        assert_eq!(labels.len(), 6);
        assert_eq!(
            labels.iter().map(|(label, _)| *label).collect::<Vec<_>>(),
            vec![
                "definitions",
                "references",
                "callers",
                "callees",
                "impact",
                "tests_for",
            ]
        );
        for &(label, kind) in &labels {
            let plan = RetrievalPlan {
                steps: vec![PlanStep {
                    kind,
                    source_refs: vec!["symbol:run".to_string()],
                }],
            };
            // The label is the kind's own `label()` and exactly what
            // rendering prints — no second spelling can drift from the text.
            assert_eq!(label, kind.label(), "kind {kind:?}");
            assert_eq!(
                render_plan_text(&plan),
                format!("1. {label} symbol:run"),
                "kind {kind:?}"
            );
        }
    }

    #[test]
    fn summarize_plan_counts_an_explore_plan() {
        let plan = lower(&[SymbolQuery::from_explore("beta").unwrap()]).unwrap();
        assert_eq!(plan_step_count(&plan), 4);
        assert_eq!(
            summarize_plan(&plan),
            vec![
                (PlanStepKind::Definitions, 1),
                (PlanStepKind::References, 1),
                (PlanStepKind::Callers, 1),
                (PlanStepKind::Callees, 1),
            ]
        );
    }

    #[test]
    fn summarize_plan_counts_all_impact_depths_together_under_impact() {
        // Impact is one kind in the summary: a step's depth is not a second
        // bucket. A depth-1 step and two depth-2 steps therefore fold into
        // one Impact entry with count 3. The key carries depth 1 as the
        // canonical representative — it does not report the depths present.
        let plan = RetrievalPlan {
            steps: vec![
                step(PlanStepKind::Impact { depth: 1 }, "symbol:run"),
                step(PlanStepKind::Impact { depth: 2 }, "symbol:run"),
                step(PlanStepKind::Impact { depth: 2 }, "symbol:open_vault"),
            ],
        };
        assert_eq!(plan_step_count(&plan), 3);
        assert_eq!(
            summarize_plan(&plan),
            vec![(PlanStepKind::Impact { depth: 1 }, 3)]
        );
    }

    #[test]
    fn summarize_plan_follows_declaration_order_and_omits_absent_kinds() {
        // Steps arrive in the order TestsFor, Callees, Impact, Definitions,
        // Callees. The summary is in PlanStepKind's declaration order
        // (Definitions, References, Callers, Callees, Impact, TestsFor), not
        // step order, and kinds with no steps are absent: References and
        // Callers are omitted here.
        let plan = RetrievalPlan {
            steps: vec![
                step(PlanStepKind::TestsFor, "symbol:gamma"),
                step(PlanStepKind::Callees, "symbol:alpha"),
                step(PlanStepKind::Impact { depth: 2 }, "symbol:beta"),
                step(PlanStepKind::Definitions, "symbol:beta"),
                step(PlanStepKind::Callees, "symbol:gamma"),
            ],
        };
        assert_eq!(
            summarize_plan(&plan),
            vec![
                (PlanStepKind::Definitions, 1),
                (PlanStepKind::Callees, 2),
                (PlanStepKind::Impact { depth: 1 }, 1),
                (PlanStepKind::TestsFor, 1),
            ]
        );
        assert_eq!(
            summarize_plan(&plan)
                .iter()
                .map(|(_, count)| count)
                .sum::<usize>(),
            plan_step_count(&plan)
        );
    }

    #[test]
    fn summarize_plan_and_count_on_an_empty_hand_built_plan_are_zero() {
        // `lower` refuses an empty IR, so this plan can only be built by
        // hand (or deserialised); both summaries report zero.
        let plan = RetrievalPlan { steps: vec![] };
        assert_eq!(plan_step_count(&plan), 0);
        assert_eq!(summarize_plan(&plan), Vec::new());
    }
}
