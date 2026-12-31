//! Language detection and structural symbol extraction.
//!
//! This is a **line scanner**, not a parser. It recognises the declarations each
//! language spells out on one line and pairs an opening brace (or an
//! indentation change, for Python) with its close. That is enough for the two
//! questions `kg` exists to answer — "where is this defined" and "who mentions
//! it" — and it is deliberately conservative: a symbol with no `end_line` is
//! better than a wrong one, because the reference scan uses ranges to decide
//! which region a mention belongs to.
//!
//! Known limits, stated rather than hidden: braces inside string literals and
//! comments are counted, so a pathological file can close a frame early; macro
//! bodies are opaque; and a declaration whose name sits on a different line from
//! its keyword is not recognised. The production `memnoth-codegraph` crate owns
//! real parsing — this scanner is what the CLI can do without it.

use std::sync::LazyLock;

use regex::Regex;

/// One declaration found in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExtractedSymbol {
    /// Declared name, without qualifiers.
    pub name: String,
    /// `fn`, `struct`, `class`, `impl`, … — the language's own word where it has one.
    pub kind: &'static str,
    /// 1-based line of the declaration.
    pub line: usize,
    /// 1-based line the declaration closes on (best effort; never before `line`).
    pub end_line: usize,
    /// Enclosing declaration's name, when one is open at this line.
    pub container: Option<String>,
    /// Whether the declaration is part of the file's public surface: `pub` in
    /// Rust, `export` in the script languages, a top-level name where the
    /// language has no keyword for it. Reports that answer "is this dead?"
    /// need this, because for TypeScript every local `const` otherwise looked
    /// like an unused export.
    pub exported: bool,
}

/// Language label for a workspace-relative path.
///
/// Unknown extensions return `"other"`: they still count as files in the graph,
/// they simply contribute no symbols, and the status report says so by name.
pub(crate) fn language_for(relative_path: &str) -> &'static str {
    let extension = relative_path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "rs" => "rust",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "jsx",
        "py" | "pyi" => "python",
        "go" => "go",
        "java" => "java",
        "cs" => "csharp",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "c" | "h" => "c",
        "rb" => "ruby",
        "php" => "php",
        "kt" | "kts" => "kotlin",
        "swift" => "swift",
        "scala" | "sc" => "scala",
        _ => "other",
    }
}

/// Whether this build can read declarations out of a language.
///
/// `language_for` labels a file even when nothing here can parse it (`json`,
/// `css`, `markdown` are all `other`). A caller that is about to treat a file's
/// text as evidence has to ask this rather than compare the label to `"other"`,
/// because `other` is also what an unrecognised extension gets.
pub(crate) fn has_scanner(language: &str) -> bool {
    matches!(
        language,
        "rust"
            | "typescript"
            | "tsx"
            | "javascript"
            | "jsx"
            | "python"
            | "go"
            | "java"
            | "csharp"
            | "kotlin"
            | "swift"
            | "scala"
            | "cpp"
            | "c"
            | "php"
            | "ruby"
    )
}

/// Extract every declaration this scanner understands from `text`.
pub(crate) fn extract(language: &str, text: &str) -> Vec<ExtractedSymbol> {
    match language {
        "rust" => brace_extract(text, detect_rust, language),
        "typescript" | "tsx" | "javascript" | "jsx" => brace_extract(text, detect_script, language),
        "python" => extract_python(text),
        "go" => brace_extract(text, detect_go, language),
        "java" | "csharp" | "kotlin" | "swift" | "scala" | "cpp" | "c" | "php" => {
            brace_extract(text, detect_typed, language)
        }
        "ruby" => extract_ruby(text),
        _ => Vec::new(),
    }
}

/// Whether a declaration is part of its file's public surface.
///
/// Only the languages that spell it out get keyword detection. Python, Go and
/// Ruby have no such keyword, so their module-level names are the surface and a
/// nested one is not — the same rule that makes `dead-code` mean something there.
fn is_exported(language: &str, line: &str, container: Option<&str>) -> bool {
    let trimmed = line.trim_start();
    match language {
        "rust" => trimmed.starts_with("pub"),
        "typescript" | "tsx" | "javascript" | "jsx" => trimmed.starts_with("export"),
        "java" | "csharp" | "kotlin" | "swift" | "scala" | "cpp" | "c" | "php" => {
            trimmed.starts_with("public")
                || trimmed.starts_with("export")
                || (container.is_none()
                    && !trimmed.starts_with("private")
                    && !trimmed.starts_with("protected")
                    && !trimmed.starts_with("internal")
                    && !trimmed.starts_with("static"))
        }
        _ => container.is_none(),
    }
}

/// A brace-delimited declaration detector: one line in, one symbol out.
type Detect = fn(&str, i32) -> Option<(String, &'static str)>;

/// State that outlives one source line: block comments and strings can span
/// lines, so braces inside them must never affect structural depth.
#[derive(Default)]
struct BraceScanState {
    block_comment_depth: i32,
    string: Option<StringScan>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StringScan {
    Double,
    Backtick,
    /// Rust raw string with this many `#` delimiters (`r#"..."#`); closes at
    /// `"` followed by the same number of `#`.
    Raw(usize),
}

fn count_braces(line: &str, state: &mut BraceScanState, multiline_quotes: bool) -> (i32, i32) {
    let mut opens = 0i32;
    let mut closes = 0i32;
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0usize;

    while i < chars.len() {
        let ch = chars[i];

        if state.block_comment_depth > 0 {
            if ch == '/' && chars.get(i + 1) == Some(&'*') {
                state.block_comment_depth += 1;
                i += 2;
                continue;
            }
            if ch == '*' && chars.get(i + 1) == Some(&'/') {
                state.block_comment_depth -= 1;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }

        if let Some(mode) = state.string {
            match mode {
                StringScan::Raw(hashes) => {
                    if ch == '"' {
                        let closes = (0..hashes).all(|h| chars.get(i + 1 + h) == Some(&'#'));
                        if closes {
                            state.string = None;
                            i += 1 + hashes;
                            continue;
                        }
                    }
                    i += 1;
                    continue;
                }
                StringScan::Double | StringScan::Backtick => {
                    if ch == '\\' {
                        i += 2;
                        continue;
                    }
                    if (mode == StringScan::Double && ch == '"')
                        || (mode == StringScan::Backtick && ch == '`')
                    {
                        state.string = None;
                    }
                    i += 1;
                    continue;
                }
            }
        }

        match ch {
            '/' if chars.get(i + 1) == Some(&'/') => break,
            '/' if chars.get(i + 1) == Some(&'*') => {
                state.block_comment_depth = 1;
                i += 2;
                continue;
            }
            '"' => state.string = Some(StringScan::Double),
            '`' => state.string = Some(StringScan::Backtick),
            // Rust raw string start: `r"..."` / `r#"..."#` (also `br#""#`).
            'r' | 'R' => {
                let mut j = i + 1;
                while chars.get(j) == Some(&'#') {
                    j += 1;
                }
                if chars.get(j) == Some(&'"') {
                    state.string = Some(StringScan::Raw(j - i - 1));
                    i = j + 1;
                    continue;
                }
            }
            // Character literals: `'x'`, `'"'`, `'{'`, `'\''`, `'\u{...}'`.
            // A lifetime (`'a`) has no closing quote and is left alone.
            '\'' => {
                if chars.get(i + 1) == Some(&'\\') {
                    let start = if matches!(chars.get(i + 2), Some(&'u') | Some(&'x')) {
                        i + 2
                    } else {
                        i + 3
                    };
                    let mut j = start;
                    while j < chars.len() && j <= i + 12 {
                        if chars[j] == '\'' {
                            i = j + 1;
                            break;
                        }
                        j += 1;
                    }
                    if i > start {
                        continue;
                    }
                } else if chars.get(i + 2) == Some(&'\'') {
                    i += 3;
                    continue;
                }
                i += 1;
                continue;
            }
            '{' => opens += 1,
            '}' => closes += 1,
            _ => {}
        }
        i += 1;
    }
    // A normal double-quoted string cannot continue past its line in most
    // languages; leaving it open swallowed every brace in the rest of the file.
    // Rust allows multi-line literals, so the caller keeps those open there.
    if !multiline_quotes
        && matches!(
            state.string,
            Some(StringScan::Double) | Some(StringScan::Backtick)
        )
    {
        state.string = None;
    }
    (opens, closes)
}

/// Walk a brace language, pairing each declaration with the line its brace closes on.
fn brace_extract(text: &str, detect: Detect, language: &str) -> Vec<ExtractedSymbol> {
    brace_extract_with_depth(text, detect, language).0
}

/// The same walk, also returning the final brace depth.
///
/// Tests use the depth to observe unbalanced braces (for example a `}` inside
/// a string literal) that the scanner counts as real braces.
fn brace_extract_with_depth(
    text: &str,
    detect: Detect,
    language: &str,
) -> (Vec<ExtractedSymbol>, i32) {
    struct Frame {
        index: usize,
        parent_depth: i32,
        name: String,
    }

    let mut symbols: Vec<ExtractedSymbol> = Vec::new();
    let mut frames: Vec<Frame> = Vec::new();
    let mut depth: i32 = 0;
    let mut last_line = 0usize;
    let mut scan_state = BraceScanState::default();
    let multiline_quotes = language == "rust";

    for (offset, raw) in text.lines().enumerate() {
        let line_number = offset + 1;
        last_line = line_number;
        let trimmed = raw.trim();
        let (opens, closes) = count_braces(raw, &mut scan_state, multiline_quotes);
        if trimmed.is_empty() {
            continue;
        }

        let before = depth;
        let container = frames.last().map(|frame| frame.name.clone());

        if let Some((name, kind)) = detect(trimmed, before) {
            let index = symbols.len();
            symbols.push(ExtractedSymbol {
                name: name.clone(),
                kind,
                line: line_number,
                end_line: line_number,
                exported: is_exported(language, raw, container.as_deref()),
                container: container.clone(),
            });
            if opens > 0 {
                frames.push(Frame {
                    index,
                    parent_depth: before,
                    name,
                });
            }
        }

        depth = (depth + opens - closes).max(0);

        // Close every frame whose body ended on this line. `>=` (not `>`) is what
        // lets a one-line `fn f() {}` close on the line it opened.
        while let Some(frame) = frames.last() {
            let closes_here =
                depth <= frame.parent_depth && line_number >= symbols[frame.index].line;
            if !closes_here {
                break;
            }
            let frame = frames.pop().expect("checked immediately above");
            symbols[frame.index].end_line = line_number;
        }
    }

    // A file that ends with an unclosed frame (truncated, or an unbalanced brace
    // inside a string) still reports the symbol; the range simply ends with the
    // file rather than pointing past it.
    for frame in frames {
        symbols[frame.index].end_line = last_line.max(symbols[frame.index].line);
    }
    (symbols, depth)
}

struct Patterns {
    rust_fn: Regex,
    rust_struct: Regex,
    rust_enum: Regex,
    rust_trait: Regex,
    rust_mod: Regex,
    rust_type: Regex,
    rust_union: Regex,
    rust_const: Regex,
    rust_static: Regex,
    rust_macro: Regex,
    script_fn: Regex,
    script_class: Regex,
    script_interface: Regex,
    script_enum: Regex,
    script_type: Regex,
    script_namespace: Regex,
    script_assign: Regex,
    script_method: Regex,
    go_fn: Regex,
    go_type: Regex,
    typed_class: Regex,
    typed_interface: Regex,
    typed_enum: Regex,
    typed_struct: Regex,
    typed_record: Regex,
    typed_protocol: Regex,
    typed_trait: Regex,
    typed_namespace: Regex,
    typed_fun: Regex,
    typed_func: Regex,
    typed_function: Regex,
    typed_method: Regex,
    typed_constructor: Regex,
}

static P: LazyLock<Patterns> = LazyLock::new(|| {
    let re = |pattern: &str| Regex::new(pattern).expect("extractor patterns are valid");
    Patterns {
        rust_fn: re(
            r#"^(?:pub(?:\([^)]*\))?\s+)?(?:default\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern\s+"[^"]*"\s+)?(?:const\s+)?fn\s+([\p{L}_][\p{L}\p{N}_]*)"#,
        ),
        rust_struct: re(r"^(?:pub(?:\([^)]*\))?\s+)?struct\s+([\p{L}_][\p{L}\p{N}_]*)"),
        rust_enum: re(r"^(?:pub(?:\([^)]*\))?\s+)?enum\s+([\p{L}_][\p{L}\p{N}_]*)"),
        rust_trait: re(r"^(?:pub(?:\([^)]*\))?\s+)?(?:unsafe\s+)?trait\s+([\p{L}_][\p{L}\p{N}_]*)"),
        rust_mod: re(r"^(?:pub(?:\([^)]*\))?\s+)?mod\s+([\p{L}_][\p{L}\p{N}_]*)"),
        rust_type: re(r"^(?:pub(?:\([^)]*\))?\s+)?type\s+([\p{L}_][\p{L}\p{N}_]*)"),
        rust_union: re(r"^(?:pub(?:\([^)]*\))?\s+)?union\s+([\p{L}_][\p{L}\p{N}_]*)"),
        rust_const: re(r"^(?:pub(?:\([^)]*\))?\s+)?const\s+([\p{L}_][\p{L}\p{N}_]*)\s*:"),
        rust_static: re(
            r"^(?:pub(?:\([^)]*\))?\s+)?static\s+(?:mut\s+)?([\p{L}_][\p{L}\p{N}_]*)\s*:",
        ),
        rust_macro: re(r"^macro_rules!\s*([\p{L}_][\p{L}\p{N}_]*)"),
        script_fn: re(r"^(?:async\s+)?function\s*\*?\s*([\p{L}_$][\p{L}\p{N}_$]*)"),
        script_class: re(r"^class\s+([\p{L}_$][\p{L}\p{N}_$]*)"),
        script_interface: re(r"^interface\s+([\p{L}_$][\p{L}\p{N}_$]*)"),
        script_enum: re(r"^enum\s+([\p{L}_$][\p{L}\p{N}_$]*)"),
        script_type: re(r"^type\s+([\p{L}_$][\p{L}\p{N}_$]*)"),
        script_namespace: re(r"^namespace\s+([\p{L}_$][\p{L}\p{N}_$]*)"),
        script_assign: re(
            r"^(?:const|let|var)\s+([\p{L}_$][\p{L}\p{N}_$]*)\s*(?::[^=]+)?=\s*(.*)$",
        ),
        script_method: re(
            r"^(?:(?:public|private|protected|static|async|readonly|get|set|override|abstract)\s+)*([\p{L}_$][\p{L}\p{N}_$]*)\s*\(",
        ),
        go_fn: re(r"^func\s+(?:\([^)]*\)\s*)?([\p{L}_][\p{L}\p{N}_]*)"),
        go_type: re(r"^type\s+([\p{L}_][\p{L}\p{N}_]*)\s+([A-Za-z]+)"),
        typed_class: re(
            r"^(?:(?:final|abstract|public|private|internal|protected|sealed|partial|static|open|data|readonly)\s+)*class\s+([\p{L}_][\p{L}\p{N}_]*)",
        ),
        typed_interface: re(
            r"^(?:(?:public|private|internal|protected|sealed|abstract|partial)\s+)*interface\s+([\p{L}_][\p{L}\p{N}_]*)",
        ),
        typed_enum: re(
            r"^(?:(?:public|private|internal|protected)\s+)*enum\s+([\p{L}_][\p{L}\p{N}_]*)",
        ),
        typed_struct: re(
            r"^(?:(?:public|private|internal|protected)\s+)*struct\s+([\p{L}_][\p{L}\p{N}_]*)",
        ),
        typed_record: re(
            r"^(?:(?:public|private|internal|protected)\s+)*record\s+([\p{L}_][\p{L}\p{N}_]*)",
        ),
        typed_protocol: re(
            r"^(?:(?:public|private|internal|protected)\s+)*protocol\s+([\p{L}_][\p{L}\p{N}_]*)",
        ),
        typed_trait: re(
            r"^(?:(?:public|private|internal|protected)\s+)*trait\s+([\p{L}_][\p{L}\p{N}_]*)",
        ),
        typed_namespace: re(
            r"^(?:(?:public|private|internal|protected)\s+)*namespace\s+([\p{L}_][\p{L}\p{N}_]*)",
        ),
        typed_fun: re(
            r"^(?:(?:public|private|internal|protected|static|override|final|open|suspend|inline)\s+)*fun\s+(?:<[^>]*>\s*)?([\p{L}_][\p{L}\p{N}_]*)",
        ),
        typed_func: re(
            r"^(?:(?:public|private|internal|protected|static|override|mutating|class)\s+)*func\s+([\p{L}_][\p{L}\p{N}_]*)",
        ),
        typed_function: re(
            r"^(?:(?:public|private|protected|static|abstract)\s+)*function\s+([\p{L}_][\p{L}\p{N}_]*)",
        ),
        // Return-type function/method declarations (C, C++, Java, C#, PHP):
        // `int cart_total(int x) {`, `public List<String> names() {`.
        typed_method: re(
            r"^(?:(?:public|private|protected|internal|static|final|abstract|virtual|override|sealed|extern|inline|constexpr|const|unsigned|signed|struct|enum|async|native|synchronized|partial|unsafe|suspend|readonly)\s+)*(?:[\p{L}_][\p{L}\p{N}_:<>\[\],*&\s]*?)\s+([\p{L}_][\p{L}\p{N}_]*)\s*\([^)]*\)\s*(?:const\s*)?(?:throws\s+[^{]+)?\{",
        ),
        // Constructors and methods with no return type inside a class body.
        typed_constructor: re(
            r"^(?:(?:public|private|protected|internal|static|final|abstract|virtual|override|sealed|extern|inline|async|native|synchronized|partial|unsafe)\s+)*([\p{L}_][\p{L}\p{N}_]*)\s*\([^;]*\)\s*(?:const\s*)?(?:throws\s+[^{]+)?\{",
        ),
    }
});

fn detect_rust(line: &str, _depth: i32) -> Option<(String, &'static str)> {
    let patterns: [(&Regex, &'static str); 10] = [
        (&P.rust_fn, "fn"),
        (&P.rust_struct, "struct"),
        (&P.rust_enum, "enum"),
        (&P.rust_trait, "trait"),
        (&P.rust_mod, "mod"),
        (&P.rust_type, "type"),
        (&P.rust_union, "union"),
        (&P.rust_const, "const"),
        (&P.rust_static, "static"),
        (&P.rust_macro, "macro"),
    ];
    for (pattern, kind) in patterns {
        if let Some(caps) = pattern.captures(line) {
            return Some((caps[1].to_string(), kind));
        }
    }
    if line.starts_with("impl") || line.starts_with("unsafe impl") {
        let rest = line
            .trim_start_matches("unsafe ")
            .trim_start_matches("impl");
        return impl_target(rest).map(|name| (name, "impl"));
    }
    None
}

/// The type an `impl` block belongs to.
///
/// `impl Display for MemoryEngine` is about `MemoryEngine`, not `Display`: the
/// traversal question is "what is in this type", so the type wins. Generics and
/// where-clauses are stripped rather than parsed.
fn impl_target(rest: &str) -> Option<String> {
    let rest = skip_generics(rest.trim());
    let rest = rest.split(" where ").next().unwrap_or(rest);
    let target = match rest.rsplit_once(" for ") {
        Some((_, after)) => after,
        None => rest,
    };
    let target = target.trim();
    let name: String = target
        .chars()
        .take_while(|ch| ch.is_alphanumeric() || *ch == '_' || *ch == ':')
        .collect();
    let name = name.rsplit("::").next().unwrap_or(&name).trim().to_string();
    if name.is_empty() || !name.starts_with(|ch: char| ch.is_alphabetic() || ch == '_') {
        return None;
    }
    Some(name)
}

fn skip_generics(text: &str) -> &str {
    if !text.starts_with('<') {
        return text;
    }
    let mut depth = 0usize;
    for (index, ch) in text.char_indices() {
        match ch {
            '<' => depth += 1,
            '>' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return text[index + 1..].trim_start();
                }
            }
            _ => {}
        }
    }
    text
}

fn detect_script(line: &str, depth: i32) -> Option<(String, &'static str)> {
    let mut body = line;
    for prefix in ["export ", "default ", "declare ", "abstract "] {
        if let Some(rest) = body.strip_prefix(prefix) {
            body = rest.trim_start();
        }
    }

    if let Some(caps) = P.script_fn.captures(body) {
        return Some((caps[1].to_string(), "function"));
    }
    let patterns: [(&Regex, &'static str); 5] = [
        (&P.script_class, "class"),
        (&P.script_interface, "interface"),
        (&P.script_enum, "enum"),
        (&P.script_type, "type"),
        (&P.script_namespace, "namespace"),
    ];
    for (pattern, kind) in patterns {
        if let Some(caps) = pattern.captures(body) {
            return Some((caps[1].to_string(), kind));
        }
    }
    if let Some(caps) = P.script_assign.captures(body) {
        let initializer = caps[2].trim_start();
        let is_function = initializer.starts_with("async function")
            || initializer.starts_with("function")
            || initializer.contains("=>");
        return Some((
            caps[1].to_string(),
            if is_function { "function" } else { "const" },
        ));
    }
    // A method is only recognised inside a body, where indentation plus a trailing
    // `{` is the shape every formatter produces. Keywords are excluded so
    // `if (x) {` cannot be stored as a declaration, and the shape check below
    // excludes calls whose argument happens to end in `{` — `useEffect(() => {`
    // was being stored as a method called `useEffect` in every component.
    if depth > 0
        && line.ends_with('{')
        && let Some(caps) = P.script_method.captures(line)
    {
        let name = caps[1].to_string();
        let from_name = &line[caps.get(1).map(|m| m.start()).unwrap_or(0)..];
        if !KEYWORDS.contains(&name.as_str()) && is_method_shape(from_name) {
            return Some((name, "method"));
        }
    }
    None
}

/// Whether a line that starts at a method's name has a *declaration* shape:
/// `name(args) {`, optionally through a return type (`name(a): R {`).
///
/// A call with a function argument also ends in `{` — `useEffect(() => {` — but
/// after its argument list comes `=>`, and a declaration never has an operator
/// between the parameter list and the body.
fn is_method_shape(from_name: &str) -> bool {
    let after_name =
        from_name.trim_start_matches(|ch: char| ch.is_alphanumeric() || ch == '_' || ch == '$');
    let Some(after_open) = after_name.trim_start().strip_prefix('(') else {
        return false;
    };
    let mut depth = 1usize;
    let mut end = None;
    for (index, ch) in after_open.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    end = Some(index);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(end) = end else {
        return false;
    };
    let after_params = after_open[end + 1..].trim();
    after_params.ends_with('{')
        && !after_params.contains('=')
        && !after_params.contains(';')
        && !after_params.contains(')')
}

fn detect_go(line: &str, _depth: i32) -> Option<(String, &'static str)> {
    if let Some(caps) = P.go_fn.captures(line) {
        return Some((caps[1].to_string(), "func"));
    }
    if let Some(caps) = P.go_type.captures(line) {
        let kind = match &caps[2] {
            "struct" => "struct",
            "interface" => "interface",
            _ => "type",
        };
        return Some((caps[1].to_string(), kind));
    }
    None
}

fn detect_typed(line: &str, depth: i32) -> Option<(String, &'static str)> {
    let patterns: [(&Regex, &'static str); 11] = [
        (&P.typed_class, "class"),
        (&P.typed_interface, "interface"),
        (&P.typed_enum, "enum"),
        (&P.typed_struct, "struct"),
        (&P.typed_record, "record"),
        (&P.typed_protocol, "protocol"),
        (&P.typed_trait, "trait"),
        (&P.typed_namespace, "namespace"),
        (&P.typed_fun, "fun"),
        (&P.typed_func, "func"),
        (&P.typed_function, "function"),
    ];
    for (pattern, kind) in patterns {
        if let Some(caps) = pattern.captures(line) {
            return Some((caps[1].to_string(), kind));
        }
    }
    // Control-flow and statement lines can look like `keyword (args) {`.
    let first_word = line
        .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
        .next()
        .unwrap_or("");
    if matches!(
        first_word,
        "if" | "else"
            | "for"
            | "foreach"
            | "while"
            | "switch"
            | "return"
            | "catch"
            | "try"
            | "do"
            | "lock"
            | "using"
            | "fixed"
            | "sizeof"
            | "delete"
            | "new"
            | "throw"
            | "case"
            | "when"
            | "synchronized"
            | "assert"
            | "defer"
    ) {
        return None;
    }
    if let Some(caps) = P.typed_method.captures(line) {
        return Some((caps[1].to_string(), "method"));
    }
    if depth > 0
        && line.ends_with('{')
        && !line.contains('=')
        && !line.contains("=>")
        && let Some(caps) = P.typed_constructor.captures(line)
    {
        return Some((caps[1].to_string(), "method"));
    }
    None
}

fn extract_python(text: &str) -> Vec<ExtractedSymbol> {
    static DEF: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:async\s+)?def\s+([\p{L}_][\p{L}\p{N}_]*)").expect("valid")
    });
    static CLASS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^class\s+([\p{L}_][\p{L}\p{N}_]*)").expect("valid"));

    let lines: Vec<&str> = text.lines().collect();
    let mut symbols: Vec<ExtractedSymbol> = Vec::new();
    let mut stack: Vec<(usize, String)> = Vec::new();

    for (offset, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = indentation(raw);
        while let Some((level, _)) = stack.last() {
            if *level >= indent {
                stack.pop();
            } else {
                break;
            }
        }
        let declaration = if let Some(caps) = DEF.captures(trimmed) {
            Some((caps[1].to_string(), "def"))
        } else {
            CLASS
                .captures(trimmed)
                .map(|caps| (caps[1].to_string(), "class"))
        };
        let Some((name, kind)) = declaration else {
            continue;
        };

        // Python has no closing brace: the body ends at the last line indented
        // further than the declaration.
        let mut end = offset + 1;
        for (next_offset, next) in lines.iter().enumerate().skip(offset + 1) {
            if next.trim().is_empty() || next.trim().starts_with('#') {
                continue;
            }
            if indentation(next) <= indent {
                break;
            }
            end = next_offset + 1;
        }

        symbols.push(ExtractedSymbol {
            name: name.clone(),
            kind,
            line: offset + 1,
            end_line: end,
            exported: stack.is_empty(),
            container: stack.last().map(|(_, name)| name.clone()),
        });
        stack.push((indent, name));
    }
    symbols
}

fn extract_ruby(text: &str) -> Vec<ExtractedSymbol> {
    static DEF: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^def\s+(?:self\.)?([\p{L}_][\p{L}\p{N}_]*[?!]?)").expect("valid")
    });
    static CLASS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^class\s+([\p{L}_][\p{L}\p{N}_:]*)").expect("valid"));
    static MODULE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^module\s+([\p{L}_][\p{L}\p{N}_:]*)").expect("valid"));

    let mut symbols = Vec::new();
    let mut container: Vec<(usize, String)> = Vec::new();
    for (offset, raw) in text.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = indentation(raw);
        while let Some((level, _)) = container.last() {
            if *level >= indent {
                container.pop();
            } else {
                break;
            }
        }
        let declaration = if let Some(caps) = DEF.captures(trimmed) {
            Some((caps[1].to_string(), "def"))
        } else if let Some(caps) = CLASS.captures(trimmed) {
            Some((caps[1].to_string(), "class"))
        } else {
            MODULE
                .captures(trimmed)
                .map(|caps| (caps[1].to_string(), "module"))
        };
        let Some((name, kind)) = declaration else {
            continue;
        };
        // Ruby closes with `end`; indentation is the convention every formatter
        // produces, and it is enough to give a body range so callers/callees can
        // attribute mentions inside a method.
        let mut end = offset + 1;
        for (next_offset, next) in text.lines().enumerate().skip(offset + 1) {
            if next.trim().is_empty() || next.trim().starts_with('#') {
                continue;
            }
            if indentation(next) <= indent {
                break;
            }
            end = next_offset + 1;
        }
        symbols.push(ExtractedSymbol {
            name: name.clone(),
            kind,
            line: offset + 1,
            end_line: end,
            exported: container.is_empty(),
            container: container.last().map(|(_, name)| name.clone()),
        });
        container.push((indent, name));
    }
    symbols
}

fn indentation(line: &str) -> usize {
    line.chars()
        .take_while(|ch| *ch == ' ' || *ch == '\t')
        .map(|ch| if ch == '\t' { 4 } else { 1 })
        .sum()
}

/// Function-like symbol kinds every detector can emit. The call-edge builder
/// and `dead-code` both ask this list, so a language whose functions use a new
/// kind cannot be silently left out of either report.
pub(crate) const FUNCTION_KINDS: &[&str] = &["fn", "function", "method", "def", "func", "fun"];

/// Whether `kind` is one of the function-like kinds a call edge can connect.
pub(crate) fn is_function_kind(kind: &str) -> bool {
    FUNCTION_KINDS.contains(&kind)
}

/// Words that look like calls but are control flow. Excluded from method
/// detection and from the reference scan so `if`, `for` and `return` cannot be
/// counted as references to a symbol that happens to share their spelling.
pub(crate) const KEYWORDS: &[&str] = &[
    "as",
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "def",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "from",
    "func",
    "function",
    "if",
    "impl",
    "import",
    "in",
    "instanceof",
    "interface",
    "let",
    "loop",
    "match",
    "mod",
    "move",
    "mut",
    "new",
    "nil",
    "none",
    "null",
    "of",
    "package",
    "private",
    "protected",
    "pub",
    "public",
    "raise",
    "ref",
    "return",
    "self",
    "static",
    "struct",
    "super",
    "switch",
    "this",
    "throw",
    "trait",
    "true",
    "try",
    "type",
    "typeof",
    "unsafe",
    "use",
    "var",
    "void",
    "where",
    "while",
    "with",
    "yield",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_declarations_are_found_with_ranges_and_containers() {
        let source = "pub struct MemoryEngine;\n\nimpl MemoryEngine {\n    pub fn open(path: &Path) -> Result<Self> {\n        todo!()\n    }\n}\n";
        let symbols = extract("rust", source);
        let names: Vec<&str> = symbols.iter().map(|symbol| symbol.name.as_str()).collect();
        assert!(names.contains(&"MemoryEngine"), "{names:?}");
        assert!(names.contains(&"open"), "{names:?}");

        let open = symbols.iter().find(|symbol| symbol.name == "open").unwrap();
        assert_eq!(open.kind, "fn");
        assert_eq!(open.line, 4);
        assert_eq!(open.end_line, 6);
        assert_eq!(open.container.as_deref(), Some("MemoryEngine"));
    }

    #[test]
    fn an_impl_target_is_the_type_not_the_trait() {
        let symbols = extract("rust", "impl Display for MemoryEngine {\n}\n");
        assert_eq!(symbols[0].name, "MemoryEngine");
        assert_eq!(symbols[0].kind, "impl");
    }

    #[test]
    fn script_declarations_and_arrow_functions_are_recognised() {
        let source = "export function run() {\n}\nexport const load = async () => {\n};\nclass Server {\n  handle(req) {\n  }\n}\n";
        let symbols = extract("typescript", source);
        let names: Vec<(&str, &str)> = symbols
            .iter()
            .map(|symbol| (symbol.name.as_str(), symbol.kind))
            .collect();
        assert!(names.contains(&("run", "function")), "{names:?}");
        assert!(names.contains(&("load", "function")), "{names:?}");
        assert!(names.contains(&("Server", "class")), "{names:?}");
        assert!(names.contains(&("handle", "method")), "{names:?}");
    }

    #[test]
    fn export_default_function_is_not_lost_to_the_prefix_strip() {
        let symbols = extract("javascript", "export default function boot() {\n}\n");
        assert_eq!(symbols[0].name, "boot");
    }

    #[test]
    fn python_bodies_end_where_the_indentation_does() {
        let source = "class Store:\n    def load(self, key):\n        return key\n\n    def other(self):\n        pass\n";
        let symbols = extract("python", source);
        let load = symbols.iter().find(|symbol| symbol.name == "load").unwrap();
        assert_eq!(load.line, 2);
        assert_eq!(load.end_line, 3);
        assert_eq!(load.container.as_deref(), Some("Store"));
        assert_eq!(symbols.iter().filter(|s| s.name == "other").count(), 1);
    }

    #[test]
    fn a_call_with_a_function_argument_is_not_a_method() {
        let source = "function Hero() {\n  useEffect(() => {\n    go();\n  }, []);\n}\n";
        let symbols = extract("tsx", source);
        assert!(
            !symbols.iter().any(|symbol| symbol.name == "useEffect"),
            "{symbols:?}"
        );
        assert!(symbols.iter().any(|symbol| symbol.name == "Hero"));
    }

    #[test]
    fn a_method_with_a_return_type_is_still_a_method() {
        let symbols = extract("typescript", "class A {\n  load(key): Row {\n  }\n}\n");
        assert!(
            symbols
                .iter()
                .any(|symbol| symbol.name == "load" && symbol.kind == "method"),
            "{symbols:?}"
        );
    }

    #[test]
    fn control_flow_is_not_a_method() {
        let symbols = extract("javascript", "function f(x) {\n  if (x) {\n  }\n}\n");
        assert!(
            !symbols.iter().any(|symbol| symbol.name == "if"),
            "{symbols:?}"
        );
    }

    #[test]
    fn unknown_extensions_are_named_not_guessed() {
        assert_eq!(language_for("README.md"), "other");
        assert_eq!(language_for("src/main.rs"), "rust");
        assert_eq!(language_for("a/b.TSX"), "tsx");
    }

    #[test]
    fn nested_rust_declarations_pair_braces_to_the_closing_line() {
        let source = "pub struct MemoryEngine;\nimpl MemoryEngine {\n    pub fn open(path: &Path) -> Result<Self> {\n        todo!()\n    }\n    fn close(&mut self) {\n        self.open = false;\n    }\n}\n";
        let symbols = brace_extract(source, detect_rust, "rust");

        let surface = symbols
            .iter()
            .find(|symbol| symbol.name == "MemoryEngine" && symbol.kind == "struct")
            .expect("struct MemoryEngine");
        assert_eq!(surface.line, 1);
        assert_eq!(surface.end_line, 1);
        assert_eq!(surface.container, None);
        assert!(surface.exported);

        let implementation = symbols
            .iter()
            .find(|symbol| symbol.name == "MemoryEngine" && symbol.kind == "impl")
            .expect("impl MemoryEngine");
        assert_eq!(implementation.line, 2);
        assert_eq!(implementation.end_line, 9);
        assert_eq!(implementation.container, None);
        assert!(!implementation.exported);

        let open = symbols
            .iter()
            .find(|symbol| symbol.name == "open")
            .expect("open");
        assert_eq!(open.kind, "fn");
        assert_eq!(open.line, 3);
        assert_eq!(open.end_line, 5);
        assert_eq!(open.container.as_deref(), Some("MemoryEngine"));
        assert!(open.exported);

        let close = symbols
            .iter()
            .find(|symbol| symbol.name == "close")
            .expect("close");
        assert_eq!(close.kind, "fn");
        assert_eq!(close.line, 6);
        assert_eq!(close.end_line, 8);
        assert_eq!(close.container.as_deref(), Some("MemoryEngine"));
        assert!(!close.exported);
    }

    #[test]
    fn one_line_declaration_closes_on_the_same_line() {
        let source = "pub fn reset(&mut self) { self.value = 0; }\n";
        let symbols = brace_extract(source, detect_rust, "rust");
        assert_eq!(symbols.len(), 1);
        let reset = &symbols[0];
        assert_eq!(reset.name, "reset");
        assert_eq!(reset.kind, "fn");
        assert_eq!(reset.line, 1);
        assert_eq!(reset.end_line, 1);
        assert_eq!(reset.container, None);
        assert!(reset.exported);
    }

    #[test]
    fn unclosed_frame_at_eof_ends_on_the_last_line() {
        let source = "fn outer() {\n    fn inner() {\n        let x = 1;";
        let symbols = brace_extract(source, detect_rust, "rust");
        let outer = symbols
            .iter()
            .find(|symbol| symbol.name == "outer")
            .expect("outer");
        let inner = symbols
            .iter()
            .find(|symbol| symbol.name == "inner")
            .expect("inner");
        assert_eq!(outer.line, 1);
        assert_eq!(outer.end_line, 3);
        assert_eq!(inner.line, 2);
        assert_eq!(inner.end_line, 3);
        assert_eq!(inner.container.as_deref(), Some("outer"));
    }

    #[test]
    fn stray_close_brace_in_string_keeps_frame_until_real_close() {
        let source = "fn f() {\n    let s = \"}\";\n    println!(\"{s}\");\n}\n";
        let symbols = extract("rust", source);
        let f = symbols.iter().find(|symbol| symbol.name == "f").expect("f");
        assert_eq!(f.line, 1);
        assert_eq!(f.end_line, 4, "the real closing brace is on line 4");
    }

    #[test]
    fn declaration_after_stray_string_brace_stays_contained() {
        let source =
            "fn f() {\n    let s = \"}\";\n    fn inside() {\n        let x = 1;\n    }\n}\n";
        let symbols = extract("rust", source);
        let f = symbols.iter().find(|symbol| symbol.name == "f").expect("f");
        let inside = symbols
            .iter()
            .find(|symbol| symbol.name == "inside")
            .expect("inside");
        assert_eq!(f.end_line, 6);
        assert_eq!(inside.line, 3);
        assert_eq!(inside.end_line, 5);
        assert_eq!(inside.container.as_deref(), Some("f"));
    }

    #[test]
    fn stray_open_brace_in_string_does_not_nest_following_declarations() {
        let source = "fn f() {\n    let s = \"{\";\n    let x = 1;\n}\nfn after() {\n}\n";
        let symbols = extract("rust", source);
        let f = symbols.iter().find(|symbol| symbol.name == "f").expect("f");
        let after = symbols
            .iter()
            .find(|symbol| symbol.name == "after")
            .expect("after");
        assert_eq!(f.end_line, 4);
        assert_eq!(after.line, 5);
        assert_eq!(after.end_line, 6);
        assert_eq!(after.container, None);
    }

    #[test]
    fn block_comments_and_nested_comments_ignore_braces() {
        let source = "fn f() {\n    /* { /* } */ } */\n    let x = 1;\n}\nfn after() {}\n";
        let (symbols, depth) = brace_extract_with_depth(source, detect_rust, "rust");
        let f = symbols.iter().find(|symbol| symbol.name == "f").expect("f");
        assert_eq!(f.end_line, 4);
        let after = symbols
            .iter()
            .find(|symbol| symbol.name == "after")
            .expect("after");
        assert_eq!(after.container, None);
        assert_eq!(depth, 0);
    }

    #[test]
    fn multiline_raw_strings_ignore_braces_until_their_closing_hash() {
        let source = r##"fn f() {
    let s = r#"
}
{
"#;
    let x = 1;
}
fn after() {
}
"##;
        let (symbols, depth) = brace_extract_with_depth(source, detect_rust, "rust");
        let f = symbols.iter().find(|symbol| symbol.name == "f").expect("f");
        assert_eq!(f.end_line, 7, "raw string braces do not close f early");
        let after = symbols
            .iter()
            .find(|symbol| symbol.name == "after")
            .expect("after");
        assert_eq!(after.line, 8);
        assert_eq!(after.end_line, 9);
        assert_eq!(after.container, None);
        assert_eq!(depth, 0);
    }

    #[test]
    fn multiline_strings_and_template_literals_ignore_braces() {
        let source =
            "fn f() {\n    let s = \"a {\n} b\";\n    let t = `x {\n}`;\n    let y = 1;\n}\n";
        let (symbols, depth) = brace_extract_with_depth(source, detect_rust, "rust");
        let f = symbols.iter().find(|symbol| symbol.name == "f").expect("f");
        assert_eq!(f.end_line, 7);
        assert_eq!(depth, 0);
    }

    #[test]
    fn python_comment_only_lines_do_not_end_a_body() {
        let source = "def f():\n    x = 1\n# unindented comment\n    y = 2\n\ndef g():\n    pass\n";
        let symbols = extract("python", source);
        let f = symbols.iter().find(|symbol| symbol.name == "f").expect("f");
        assert_eq!(f.end_line, 4);
    }

    #[test]
    fn quote_char_literals_and_escapes_keep_containers() {
        let source = "pub fn is_open(c: char) -> bool {\n    c == '\"'\n}\n\npub fn escapes(c: char) -> bool {\n    c == '\\'' || c == '{' || c == '}'\n}\n\npub fn helper() -> u32 {\n    1\n}\n\npub fn total() -> u32 {\n    helper() + 2\n}\n";
        let symbols = extract("rust", source);
        let is_open = symbols.iter().find(|s| s.name == "is_open").unwrap();
        assert_eq!(is_open.end_line, 3);
        let escapes = symbols.iter().find(|s| s.name == "escapes").unwrap();
        assert_eq!(escapes.end_line, 7);
        let total = symbols.iter().find(|s| s.name == "total").unwrap();
        assert_eq!(total.line, 13);
        assert_eq!(total.end_line, 15);
        let lifetime = extract(
            "rust",
            "pub fn borrow<'a>(s: &'a str) -> &'a str {\n    s\n}\n",
        );
        assert_eq!(lifetime[0].end_line, 3);
    }

    #[test]
    fn javascript_regex_with_quote_or_backtick_does_not_swallow_braces() {
        let source = "function isOpen(s) {\n  return /[\"`]/.test(s);\n}\n\nfunction helper() {\n  return 1;\n}\n\nfunction total() {\n  return helper() + 2;\n}\n";
        let symbols = extract("javascript", source);
        let is_open = symbols.iter().find(|s| s.name == "isOpen").unwrap();
        assert_eq!(is_open.end_line, 3);
        let total = symbols.iter().find(|s| s.name == "total").unwrap();
        assert_eq!(total.line, 9);
        assert_eq!(total.end_line, 11);
    }

    #[test]
    fn unicode_identifiers_are_preserved() {
        let python =
            "def größe_messen():\n    pass\n\ndef café():\n    pass\n\ndef 计算():\n    pass\n";
        let names: Vec<String> = extract("python", python)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert!(names.contains(&"größe_messen".to_string()), "{names:?}");
        assert!(names.contains(&"café".to_string()), "{names:?}");
        assert!(names.contains(&"计算".to_string()), "{names:?}");
        let rust = extract("rust", "pub fn café() {}\n");
        assert_eq!(rust[0].name, "café");
        let ts = extract("typescript", "export function größe_messen() {\n}\n");
        assert_eq!(ts[0].name, "größe_messen");
    }

    #[test]
    fn typed_languages_find_functions_and_methods() {
        let c = "int cart_total(int x) {\n    return x;\n}\nint main(void) {\n    return cart_total(1);\n}\n";
        let c_symbols = extract("c", c);
        let names: Vec<&str> = c_symbols.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"cart_total"), "{names:?}");
        assert!(names.contains(&"main"), "{names:?}");

        let java = "public class Cart {\n    public int total(int x) {\n        if (x > 0) {\n            return x;\n        }\n        return 0;\n    }\n}\n";
        let symbols = extract("java", java);
        let names: Vec<&str> = symbols.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"Cart"), "{names:?}");
        let total = symbols.iter().find(|s| s.name == "total").expect("total");
        assert_eq!(total.kind, "method");
        assert!(!names.contains(&"if"), "{names:?}");
        assert!(!names.contains(&"return"), "{names:?}");

        let csharp = "public class Cart {\n    public int Total(int x) {\n        return x;\n    }\n    public Cart() {\n    }\n}\n";
        let symbols = extract("csharp", csharp);
        assert!(
            symbols
                .iter()
                .any(|s| s.name == "Total" && s.kind == "method")
        );

        let cpp =
            "int total(int x) const {\n    return x;\n}\nint main() {\n    return total(1);\n}\n";
        let cpp_symbols = extract("cpp", cpp);
        let names: Vec<&str> = cpp_symbols.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"total"), "{names:?}");
        assert!(names.contains(&"main"), "{names:?}");
    }

    #[test]
    fn shared_function_kinds_cover_every_language() {
        let fixtures: [(&str, &str, &str); 12] = [
            ("rust", "pub fn used() {}\n", "used"),
            ("typescript", "export function used() {\n}\n", "used"),
            ("python", "def used():\n    pass\n", "used"),
            ("ruby", "def used\n  1\nend\n", "used"),
            ("go", "func Used() {\n}\n", "Used"),
            (
                "java",
                "public class C {\n  public int used() {\n    return 1;\n  }\n}\n",
                "used",
            ),
            (
                "csharp",
                "public class C {\n  public int Used() {\n    return 1;\n  }\n}\n",
                "Used",
            ),
            ("cpp", "int used() {\n  return 1;\n}\n", "used"),
            ("c", "int used(void) {\n  return 1;\n}\n", "used"),
            ("kotlin", "fun used(): Int {\n  return 1\n}\n", "used"),
            ("swift", "func used() -> Int {\n  return 1\n}\n", "used"),
            ("php", "function used() {\n  return 1;\n}\n", "used"),
        ];
        for (language, source, name) in fixtures {
            let symbols = extract(language, source);
            let symbol = symbols
                .iter()
                .find(|symbol| symbol.name == name)
                .unwrap_or_else(|| panic!("{language}: {name} missing from {symbols:?}"));
            assert!(
                is_function_kind(symbol.kind),
                "{language}: kind {:?} is missing from FUNCTION_KINDS",
                symbol.kind
            );
        }
    }
}
