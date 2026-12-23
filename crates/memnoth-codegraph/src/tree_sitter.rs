//! Tree-sitter parsing for top eight languages (W7-08).
//!
//! This module compiles parsers for the languages in [`crate::lsp::TOP_EIGHT_LANGUAGES`]
//! and uses tree-sitter queries to extract symbols and references with
//! [`Precision::TreeSitter`] — stronger than lexical name matching, weaker
//! than a fully type-resolved language server. When tree-sitter is not
//! compiled in (or a language has no grammar), callers fall back to the
//! zero-dependency lexical scanner ([`crate::Precision::Lexical`]).
//!
//! The grammars are loaded once at startup from the `tree-sitter-*` crates'
//! embedded language pointers.
//!
//! Astro (`.astro`) is registered alongside the eight: its grammar declares
//! frontmatter and `<script>` bodies as TypeScript injections, and symbols
//! and references are read through those injected ranges with their ranges
//! shifted back into the `.astro` file (see `astro_symbols`).

use std::collections::HashMap;
use std::sync::OnceLock;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use streaming_iterator::StreamingIterator;
use tree_sitter::{Language, Node, Parser, Query, QueryCursor, Tree};

use crate::lsp::TOP_EIGHT_LANGUAGES;
use crate::precision::Precision;

/// One parsed file: the tree plus the language it was parsed with.
#[derive(Debug, Clone)]
pub struct ParsedFile {
    pub tree: Tree,
    pub language: String,
    pub source: Vec<u8>,
}

/// A symbol extracted by tree-sitter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeSymbol {
    pub name: String,
    pub kind: String,
    pub byte_range: (usize, usize),
    pub row_range: (usize, usize),
    pub precision: Precision,
}

/// A reference extracted by tree-sitter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeReference {
    pub name: String,
    pub byte_range: (usize, usize),
    pub row_range: (usize, usize),
    pub precision: Precision,
}

/// One syntax error found by tree-sitter, with 1-based line and column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyntaxIssue {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

/// Syntax errors in `source` parsed as `language`.
///
/// Tree-sitter recovers from malformed input, so an unparsable file is still a
/// tree: every `ERROR` node and every missing token becomes one issue. A file
/// that parses cleanly returns an empty list. Languages without a compiled
/// grammar return an error instead of pretending the file is clean.
pub fn syntax_issues(language: &str, source: &[u8]) -> Result<Vec<SyntaxIssue>> {
    let parser = TreeSitter::new()?;
    let parsed = parser.parse(language, source)?;
    let mut issues = Vec::new();
    collect_syntax_issues(
        parsed.tree.root_node(),
        parsed.source.as_slice(),
        &mut issues,
    );
    issues.sort_by(|a, b| (a.line, a.column, &a.message).cmp(&(b.line, b.column, &b.message)));
    issues.dedup_by(|a, b| a.line == b.line && a.column == b.column && a.message == b.message);
    Ok(issues)
}

fn collect_syntax_issues(node: Node<'_>, source: &[u8], issues: &mut Vec<SyntaxIssue>) {
    if issues.len() >= 100 {
        return;
    }
    if node.is_error() || node.is_missing() {
        let start = node.start_position();
        let message = if node.is_missing() {
            format!("syntax error: missing `{}`", node.kind())
        } else {
            let text = node.utf8_text(source).unwrap_or("");
            let snippet: String = text
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .chars()
                .take(60)
                .collect();
            if snippet.is_empty() {
                "syntax error: unexpected token".to_string()
            } else {
                format!("syntax error near `{snippet}`")
            }
        };
        issues.push(SyntaxIssue {
            line: start.row + 1,
            column: start.column + 1,
            message,
        });
    }
    for index in 0..node.child_count() {
        if let Some(child) = node.child(index) {
            collect_syntax_issues(child, source, issues);
        }
    }
}

/// The tree-sitter query pool: one query set per language.
pub struct TreeSitter {
    queries: OnceLock<HashMap<String, HashMap<String, Query>>>,
}

/// Query keys stored per language.
const SYMBOL_QUERY: &str = "symbols";
const REFERENCE_QUERY: &str = "references";

impl TreeSitter {
    /// Build the query pool for the top eight languages.
    pub fn new() -> Result<Self> {
        Ok(Self {
            queries: OnceLock::new(),
        })
    }

    /// Parse `source` as `language`, returning the syntax tree.
    pub fn parse(&self, language: &str, source: &[u8]) -> Result<ParsedFile> {
        let lang_ptr = language_pointer(language)?;
        let mut parser = Parser::new();
        parser.set_language(&lang_ptr)?;
        let tree = parser
            .parse(source, None)
            .ok_or_else(|| anyhow::anyhow!("failed to parse {language}"))?;
        Ok(ParsedFile {
            tree,
            language: language.to_string(),
            source: source.to_vec(),
        })
    }

    /// Extract symbols from `source` using tree-sitter queries.
    pub fn symbols(&self, language: &str, source: &[u8]) -> Result<Vec<TreeSymbol>> {
        let parsed = self.parse(language, source)?;
        if language == "astro" {
            return self.astro_symbols(&parsed);
        }
        let query = self.query_for(language, SYMBOL_QUERY)?;
        let mut symbols = Vec::new();
        let mut cursor = QueryCursor::new();
        let mut captures =
            cursor.captures(query, parsed.tree.root_node(), parsed.source.as_slice());
        while let Some((mat, _i)) = captures.next() {
            for capture in mat.captures {
                let node = capture.node;
                let name = node
                    .utf8_text(parsed.source.as_slice())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if name.is_empty() {
                    continue;
                }
                let range = node.byte_range();
                let start_line = node.start_position().row;
                let end_line = node.end_position().row;
                let kind = node
                    .parent()
                    .map(|parent| parent.kind().to_string())
                    .unwrap_or_else(|| node.kind().to_string());
                symbols.push(TreeSymbol {
                    name,
                    kind,
                    byte_range: (range.start, range.end),
                    row_range: (start_line, end_line),
                    precision: Precision::TreeSitter,
                });
            }
        }
        Ok(symbols)
    }

    /// Extract references from `source` using tree-sitter queries.
    pub fn references(&self, language: &str, source: &[u8]) -> Result<Vec<TreeReference>> {
        let parsed = self.parse(language, source)?;
        if language == "astro" {
            return self.astro_references(&parsed);
        }
        let query = self.query_for(language, REFERENCE_QUERY)?;
        let mut refs = Vec::new();
        let mut cursor = QueryCursor::new();
        let mut captures =
            cursor.captures(query, parsed.tree.root_node(), parsed.source.as_slice());
        while let Some((mat, _i)) = captures.next() {
            for capture in mat.captures {
                let node = capture.node;
                let name = node
                    .utf8_text(parsed.source.as_slice())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if name.is_empty() {
                    continue;
                }
                let range = node.byte_range();
                let start_line = node.start_position().row;
                let end_line = node.end_position().row;
                refs.push(TreeReference {
                    name,
                    byte_range: (range.start, range.end),
                    row_range: (start_line, end_line),
                    precision: Precision::TreeSitter,
                });
            }
        }
        Ok(refs)
    }

    /// Symbols declared in an Astro file's injected TypeScript.
    ///
    /// The Astro grammar's own tree carries no declaration nodes: its
    /// `node-types.json` leaves frontmatter as an opaque
    /// `frontmatter_js_block` and `<script>` bodies as `raw_text`, and its
    /// shipped `injections.scm` declares both of those ranges TypeScript.
    /// Reading declarations therefore goes through that injection — each
    /// injected range is parsed with the TypeScript grammar and its symbol
    /// ranges are shifted back by the range's byte and row offset — rather
    /// than through a query against the Astro tree, which has nothing to
    /// capture. A malformed file (unclosed frontmatter, broken markup)
    /// still parses to a tree with error nodes, so this returns whatever
    /// the injected ranges yielded, possibly nothing, instead of failing.
    fn astro_symbols(&self, parsed: &ParsedFile) -> Result<Vec<TreeSymbol>> {
        let query = self.query_for("typescript", SYMBOL_QUERY)?;
        let mut symbols = Vec::new();
        for (byte_start, byte_end, row_start) in injection_blocks(parsed) {
            let slice = &parsed.source[byte_start..byte_end];
            let injected = self.parse("typescript", slice)?;
            let mut cursor = QueryCursor::new();
            let mut captures =
                cursor.captures(query, injected.tree.root_node(), injected.source.as_slice());
            while let Some((mat, _i)) = captures.next() {
                for capture in mat.captures {
                    let node = capture.node;
                    let name = node
                        .utf8_text(injected.source.as_slice())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if name.is_empty() {
                        continue;
                    }
                    let range = node.byte_range();
                    // the name node's parent is the declaration itself
                    // (`function_declaration`, `interface_declaration`,
                    // `variable_declarator`, ...), which is the kind a
                    // graph row wants; the name node alone is only ever
                    // an `identifier`/`type_identifier`.
                    let kind = node
                        .parent()
                        .map(|parent| parent.kind().to_string())
                        .unwrap_or_else(|| node.kind().to_string());
                    symbols.push(TreeSymbol {
                        name,
                        kind,
                        byte_range: (range.start + byte_start, range.end + byte_start),
                        row_range: (
                            node.start_position().row + row_start,
                            node.end_position().row + row_start,
                        ),
                        precision: Precision::TreeSitter,
                    });
                }
            }
        }
        Ok(symbols)
    }

    /// References in an Astro file's injected TypeScript; see
    /// [`Self::astro_symbols`] for why this goes through the injection.
    fn astro_references(&self, parsed: &ParsedFile) -> Result<Vec<TreeReference>> {
        let query = self.query_for("typescript", REFERENCE_QUERY)?;
        let mut refs = Vec::new();
        for (byte_start, byte_end, row_start) in injection_blocks(parsed) {
            let slice = &parsed.source[byte_start..byte_end];
            let injected = self.parse("typescript", slice)?;
            let mut cursor = QueryCursor::new();
            let mut captures =
                cursor.captures(query, injected.tree.root_node(), injected.source.as_slice());
            while let Some((mat, _i)) = captures.next() {
                for capture in mat.captures {
                    let node = capture.node;
                    let name = node
                        .utf8_text(injected.source.as_slice())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if name.is_empty() {
                        continue;
                    }
                    let range = node.byte_range();
                    refs.push(TreeReference {
                        name,
                        byte_range: (range.start + byte_start, range.end + byte_start),
                        row_range: (
                            node.start_position().row + row_start,
                            node.end_position().row + row_start,
                        ),
                        precision: Precision::TreeSitter,
                    });
                }
            }
        }
        Ok(refs)
    }

    /// Load (lazily) the symbol and reference queries for `language`.
    fn query_for(&self, language: &str, kind: &str) -> Result<&Query> {
        let queries = self.queries.get_or_init(|| {
            let mut map = HashMap::new();
            for lang in TOP_EIGHT_LANGUAGES.iter().copied().chain(["tsx", "jsx"]) {
                let mut lang_map = HashMap::new();
                if let Ok(lang_ptr) = language_pointer(lang) {
                    let symbol_q = symbol_queries().get(lang).copied().unwrap_or("");
                    let reference_q = reference_queries().get(lang).copied().unwrap_or("");
                    if let Ok(q) = Query::new(&lang_ptr, symbol_q) {
                        lang_map.insert(SYMBOL_QUERY.to_string(), q);
                    }
                    if let Ok(q) = Query::new(&lang_ptr, reference_q) {
                        lang_map.insert(REFERENCE_QUERY.to_string(), q);
                    }
                }
                map.insert(lang.to_string(), lang_map);
            }
            map
        });
        let lang_map = queries
            .get(language)
            .ok_or_else(|| anyhow::anyhow!("no queries for {language}"))?;
        lang_map
            .get(kind)
            .ok_or_else(|| anyhow::anyhow!("no {kind} query for {language}"))
    }
}

impl Default for TreeSitter {
    fn default() -> Self {
        Self::new().expect("tree-sitter pool should build")
    }
}

/// The TypeScript-injected ranges of an Astro tree, as
/// `(byte_start, byte_end, start_row)` triples.
///
/// These are exactly the ranges the grammar's `injections.scm` marks as
/// TypeScript: frontmatter (`frontmatter_js_block`) and `<script>` bodies
/// (`raw_text` under a `script_element` — `raw_text` under a `style_element`
/// is CSS and is left alone). <style> and template expressions are not
/// declaration sites, so they are not collected.
fn injection_blocks(parsed: &ParsedFile) -> Vec<(usize, usize, usize)> {
    let mut blocks = Vec::new();
    collect_injection_blocks(parsed.tree.root_node(), None, &mut blocks);
    blocks
}

fn collect_injection_blocks(
    node: Node<'_>,
    parent_kind: Option<&str>,
    blocks: &mut Vec<(usize, usize, usize)>,
) {
    let kind = node.kind();
    if kind == "frontmatter_js_block"
        || (kind == "raw_text" && parent_kind == Some("script_element"))
    {
        let range = node.byte_range();
        blocks.push((range.start, range.end, node.start_position().row));
    }
    for index in 0..node.child_count() {
        if let Some(child) = node.child(index) {
            collect_injection_blocks(child, Some(kind), blocks);
        }
    }
}

/// Tree-sitter language pointers for the top eight languages.
///
/// Each grammar crate exposes a `LANGUAGE` constant (`LanguageFn`) that we
/// convert into a [`Language`] via `Into`.
fn language_pointer(language: &str) -> Result<Language> {
    match language {
        "rust" => Ok(tree_sitter_rust::LANGUAGE.into()),
        "python" => Ok(tree_sitter_python::LANGUAGE.into()),
        "typescript" => Ok(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        "javascript" => Ok(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        "tsx" | "jsx" => Ok(tree_sitter_typescript::LANGUAGE_TSX.into()),
        "go" => Ok(tree_sitter_go::LANGUAGE.into()),
        "java" => Ok(tree_sitter_java::LANGUAGE.into()),
        "cpp" => Ok(tree_sitter_cpp::LANGUAGE.into()),
        "ruby" => Ok(tree_sitter_ruby::LANGUAGE.into()),
        // astro has no entry in the query maps below: its tree has no
        // declaration nodes to capture, so `symbols`/`references` read its
        // TypeScript injection instead (see `astro_symbols`).
        "astro" => Ok(tree_sitter_astro_next::LANGUAGE.into()),
        other => Err(anyhow::anyhow!("unsupported tree-sitter language: {other}")),
    }
}

/// Query sources for symbol extraction per language.
static SYMBOL_QUERIES: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
static REFERENCE_QUERIES: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();

fn symbol_queries() -> &'static HashMap<&'static str, &'static str> {
    SYMBOL_QUERIES.get_or_init(|| {
        HashMap::from([
            (
                "rust",
                r#"
(function_item name: (identifier) @name)
(struct_item name: (type_identifier) @name)
(enum_item name: (type_identifier) @name)
(trait_item name: (type_identifier) @name)
(mod_item name: (identifier) @name)
(const_item name: (identifier) @name)
(type_item name: (type_identifier) @name)
(macro_definition name: (identifier) @name)
"#,
            ),
            (
                "python",
                r#"
(function_definition name: (identifier) @name)
(class_definition name: (identifier) @name)
"#,
            ),
            (
                "typescript",
                r#"
(function_declaration name: (identifier) @name)
(class_declaration name: (type_identifier) @name)
(method_definition name: (property_identifier) @name)
(interface_declaration name: (type_identifier) @name)
(type_alias_declaration name: (type_identifier) @name)
(variable_declarator name: (identifier) @name)
(enum_declaration name: (identifier) @name)
"#,
            ),
            (
                "tsx",
                r#"
(function_declaration name: (identifier) @name)
(class_declaration name: (type_identifier) @name)
(method_definition name: (property_identifier) @name)
(interface_declaration name: (type_identifier) @name)
(type_alias_declaration name: (type_identifier) @name)
(variable_declarator name: (identifier) @name)
(enum_declaration name: (identifier) @name)
"#,
            ),
            (
                "jsx",
                r#"
(function_declaration name: (identifier) @name)
(class_declaration name: (type_identifier) @name)
(method_definition name: (property_identifier) @name)
(variable_declarator name: (identifier) @name)
"#,
            ),
            (
                // JavaScript is parsed by the TypeScript grammar, which is why
                // `language_pointer` hands the same pointer to both names — so
                // the query names have to be the TypeScript ones.
                "javascript",
                r#"
(function_declaration name: (identifier) @name)
(class_declaration name: (type_identifier) @name)
(method_definition name: (property_identifier) @name)
(variable_declarator name: (identifier) @name)
"#,
            ),
            (
                "go",
                r#"
(function_declaration name: (identifier) @name)
(method_declaration name: (field_identifier) @name)
(type_spec name: (type_identifier) @name)
"#,
            ),
            (
                "java",
                r#"
(method_declaration name: (identifier) @name)
(class_declaration name: (identifier) @name)
(interface_declaration name: (identifier) @name)
(enum_declaration name: (identifier) @name)
(constructor_declaration name: (identifier) @name)
"#,
            ),
            (
                "cpp",
                r#"
(function_definition declarator: (function_declarator declarator: (identifier) @name))
(function_definition declarator: (pointer_declarator declarator: (function_declarator declarator: (identifier) @name)))
(class_specifier name: (type_identifier) @name)
(struct_specifier name: (type_identifier) @name)
"#,
            ),
            (
                "ruby",
                r#"
(method name: (identifier) @name)
(class name: (constant) @name)
(module name: (constant) @name)
"#,
            ),
        ])
    })
}

fn reference_queries() -> &'static HashMap<&'static str, &'static str> {
    REFERENCE_QUERIES.get_or_init(|| {
        HashMap::from([
            (
                "rust",
                r#"
(call_expression function: (identifier) @ref)
(call_expression function: (field_expression field: (field_identifier) @ref))
(call_expression function: (scoped_identifier name: (identifier) @ref))
"#,
            ),
            (
                "python",
                r#"
(call function: (identifier) @ref)
(call function: (attribute attribute: (identifier) @ref))
"#,
            ),
            (
                "typescript",
                r#"
(call_expression function: (identifier) @ref)
(call_expression function: (member_expression property: (property_identifier) @ref))
"#,
            ),
            (
                "tsx",
                r#"
(call_expression function: (identifier) @ref)
(call_expression function: (member_expression property: (property_identifier) @ref))
"#,
            ),
            (
                "jsx",
                r#"
(call_expression function: (identifier) @ref)
(call_expression function: (member_expression property: (property_identifier) @ref))
"#,
            ),
            (
                "javascript",
                r#"
(call_expression function: (identifier) @ref)
(call_expression function: (member_expression property: (property_identifier) @ref))
"#,
            ),
            (
                "go",
                r#"
(call_expression function: (identifier) @ref)
(call_expression function: (selector_expression field: (field_identifier) @ref))
"#,
            ),
            (
                "java",
                r#"
(method_invocation name: (identifier) @ref)
(object_creation_expression type: (type_identifier) @ref)
"#,
            ),
            (
                "cpp",
                r#"
(call_expression function: (identifier) @ref)
(call_expression function: (field_expression field: (field_identifier) @ref))
"#,
            ),
            (
                "ruby",
                r#"
(call method: (identifier) @ref)
"#,
            ),
        ])
    })
}

#[cfg(test)]
mod eight_language_tests {
    use super::*;
    use crate::lsp::TOP_EIGHT_LANGUAGES;

    /// One declaration named `alpha` per language, in that language's own syntax.
    const FIXTURES: [(&str, &str); 8] = [
        ("rust", "fn alpha() {}\n"),
        ("python", "def alpha():\n    pass\n"),
        ("typescript", "function alpha(): void {}\n"),
        ("javascript", "function alpha() {}\n"),
        ("go", "package main\nfunc alpha() {}\n"),
        ("java", "class Box { void alpha() {} }\n"),
        ("cpp", "int alpha() { return 0; }\n"),
        ("ruby", "def alpha\nend\n"),
    ];

    #[test]
    fn every_top_eight_language_yields_the_declaration_it_parsed() {
        let parser = TreeSitter::new().expect("the query pool builds");
        for (language, source) in FIXTURES {
            let symbols = parser
                .symbols(language, source.as_bytes())
                .unwrap_or_else(|error| panic!("{language} has no symbol query: {error}"));
            assert!(
                symbols.iter().any(|symbol| symbol.name == "alpha"),
                "{language} produced no `alpha` declaration: {symbols:?}"
            );
            assert!(
                symbols
                    .iter()
                    .all(|symbol| symbol.precision == Precision::TreeSitter),
                "{language} must report tree-sitter precision, not a guess"
            );
        }
    }

    #[test]
    fn every_top_eight_language_has_a_reference_query() {
        let parser = TreeSitter::new().expect("the query pool builds");
        for (language, source) in FIXTURES {
            parser
                .references(language, source.as_bytes())
                .unwrap_or_else(|error| panic!("{language} has no reference query: {error}"));
        }
    }

    #[test]
    fn tsx_and_jsx_extract_component_and_type_declarations() {
        let parser = TreeSitter::new().expect("the query pool builds");
        let tsx = "export interface Props { title: string }\nexport function Hero({ title }: Props) { return <h1>{title}</h1>; }\nexport const Badge = () => <span>ok</span>;\nexport enum Tone { Warm, Cool }\n";
        let symbols = parser
            .symbols("tsx", tsx.as_bytes())
            .expect("the tsx query runs");
        for name in ["Props", "Hero", "Badge", "Tone"] {
            assert!(
                symbols.iter().any(|symbol| symbol.name == name),
                "tsx missing `{name}`: {symbols:?}"
            );
        }
        let jsx = "export default function App() { return <main />; }\nexport const Panel = () => <section />;\n";
        let symbols = parser
            .symbols("jsx", jsx.as_bytes())
            .expect("the jsx query runs");
        for name in ["App", "Panel"] {
            assert!(
                symbols.iter().any(|symbol| symbol.name == name),
                "jsx missing `{name}`: {symbols:?}"
            );
        }
    }

    #[test]
    fn the_fixture_list_covers_the_declared_surface() {
        for language in TOP_EIGHT_LANGUAGES {
            assert!(
                FIXTURES.iter().any(|(name, _)| *name == language),
                "{language} is promised but has no fixture"
            );
        }
    }
}

#[cfg(test)]
mod astro_tests {
    use super::*;

    /// Frontmatter declarations (an exported async function, a const and an
    /// interface), a `<script>` declaration, and template markup around
    /// them — the shape of a real `.astro` component.
    const FIXTURE: &str = "---\nexport interface Props {\n  title?: string;\n}\nexport const pageSize = 24;\nexport async function fetchTitle(): Promise<string> {\n  return \"hi\";\n}\nconst local = fetchTitle();\n---\n<h1>{Props}</h1>\n<script>\nfunction onReady() { return pageSize; }\n</script>\n";

    #[test]
    fn frontmatter_and_script_declarations_become_symbols() {
        let parser = TreeSitter::new().expect("the query pool builds");
        let symbols = parser
            .symbols("astro", FIXTURE.as_bytes())
            .expect("astro symbols extract");
        assert!(
            symbols.len() >= 4,
            "frontmatter and script declarations were extracted: {symbols:?}"
        );
        for (name, kind) in [
            ("Props", "interface_declaration"),
            ("pageSize", "variable_declarator"),
            ("fetchTitle", "function_declaration"),
            ("onReady", "function_declaration"),
        ] {
            let symbol = symbols
                .iter()
                .find(|symbol| symbol.name == name)
                .unwrap_or_else(|| panic!("no `{name}` symbol in {symbols:?}"));
            assert_eq!(symbol.kind, kind, "`{name}` keeps its declaration kind");
            assert_eq!(
                &FIXTURE[symbol.byte_range.0..symbol.byte_range.1],
                name,
                "`{name}` byte range slices the name out of the .astro source"
            );
            assert_eq!(
                symbol.precision,
                Precision::TreeSitter,
                "`{name}` must report tree-sitter precision"
            );
        }
        // `fetchTitle` is declared on the sixth line of the fixture: the
        // injection's row offset lands it back in the .astro file.
        let fetch_title = symbols
            .iter()
            .find(|symbol| symbol.name == "fetchTitle")
            .unwrap();
        assert_eq!(fetch_title.row_range.0, 5);
    }

    #[test]
    fn astro_references_come_from_the_frontmatter_injection() {
        let parser = TreeSitter::new().expect("the query pool builds");
        let refs = parser
            .references("astro", FIXTURE.as_bytes())
            .expect("astro references extract");
        assert!(
            refs.iter().any(|reference| reference.name == "fetchTitle"),
            "the frontmatter call to fetchTitle is a reference: {refs:?}"
        );
    }

    #[test]
    fn malformed_and_template_only_astro_files_do_not_fail() {
        let parser = TreeSitter::new().expect("the query pool builds");
        // Unclosed frontmatter and broken markup are parse errors in the
        // grammar, not extraction failures: the file still yields whatever
        // its (partial) injection contains and never panics.
        let malformed = parser.symbols("astro", b"---\nconst broken = 1;\n<div>never closed\n");
        assert!(malformed.is_ok(), "malformed astro extracts: {malformed:?}");
        let template_only = parser
            .symbols(
                "astro",
                b"<h1>Hello</h1>\n<style>.a { color: red; }</style>\n",
            )
            .expect("template-only astro extracts");
        assert!(
            template_only.is_empty(),
            "markup and styles declare no graph symbols: {template_only:?}"
        );
    }
}
