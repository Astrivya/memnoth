//! Design-token entities for the code graph.
//!
//! The structural index reads code declarations; this companion reads CSS
//! custom properties, Tailwind configs and the project's stored design brief,
//! producing queryable `design_token` / `design_category` symbols with the
//! same search and impact surface as code symbols.

use std::collections::BTreeMap;
use std::path::Path;

use crate::kg::extract::ExtractedSymbol;
use crate::kg::store::Graph;

/// Synthetic graph path for design entities, so a re-index replaces them as
/// one unit and never touches real source files.
pub(crate) const DESIGN_PATH: &str = ".memnoth/design-brief";

fn token(
    name: String,
    kind: &'static str,
    line: usize,
    container: Option<&str>,
) -> ExtractedSymbol {
    ExtractedSymbol {
        name: name.trim().to_string(),
        kind,
        line: line.max(1),
        end_line: line.max(1),
        container: container.map(str::to_string),
        exported: true,
    }
}

/// Extract design symbols from the stored brief and design files under
/// `root`. Deterministic order: categories first, then tokens sorted by name.
pub(crate) fn extract(root: &Path) -> Vec<ExtractedSymbol> {
    let mut tokens: BTreeMap<String, ExtractedSymbol> = BTreeMap::new();
    let mut categories: BTreeMap<String, ExtractedSymbol> = BTreeMap::new();

    let mut category = |name: &str, line: usize| {
        categories
            .entry(name.to_string())
            .or_insert_with(|| token(name.to_string(), "design_category", line, None));
    };

    if let Some(brief) = crate::design_brief::stored_brief(root) {
        let lower = brief.to_ascii_lowercase();
        if lower.contains("color")
            || lower.contains("colour")
            || lower.contains("palette")
            || brief.contains('#')
        {
            category("brand colors", 1);
        }
        if lower.contains("font") || lower.contains("typography") || lower.contains("typeface") {
            category("typography", 1);
        }
        if lower.contains("seo") || lower.contains("metadata") || lower.contains("search engine") {
            category("seo metadata", 1);
        }
        for word in brief.split_whitespace() {
            let cleaned = word.trim_matches(|ch: char| !ch.is_ascii_alphanumeric() && ch != '#');
            if cleaned.starts_with('#')
                && (4..=9).contains(&cleaned.len())
                && cleaned[1..].chars().all(|ch| ch.is_ascii_hexdigit())
            {
                let name = format!("brand colors {cleaned}");
                tokens.insert(
                    name.clone(),
                    token(name, "design_token", 1, Some("brand colors")),
                );
            }
        }
        // Font family names mentioned after "font" words are useful tokens.
        for line in brief.lines() {
            let lower_line = line.to_ascii_lowercase();
            if lower_line.contains("font") || lower_line.contains("typography") {
                for word in line.split_whitespace() {
                    let cleaned = word.trim_matches(|ch: char| !ch.is_ascii_alphanumeric());
                    if cleaned.len() >= 3
                        && !matches!(
                            cleaned.to_ascii_lowercase().as_str(),
                            "font" | "fonts" | "typography" | "with" | "and" | "the" | "use"
                        )
                        && cleaned.chars().next().is_some_and(|c| c.is_uppercase())
                    {
                        let name = format!("typography {cleaned}");
                        tokens.insert(
                            name.clone(),
                            token(name, "design_token", 1, Some("typography")),
                        );
                    }
                }
            }
        }
    }

    let mut sources = Vec::new();
    collect_design_files(root, 0, &mut sources);
    for path in sources {
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let name_lower = relative.to_ascii_lowercase();
        if name_lower.ends_with(".css") {
            for (index, line) in text.lines().enumerate() {
                let trimmed = line.trim();
                if !trimmed.starts_with("--") {
                    continue;
                }
                let Some((raw_name, raw_value)) = trimmed.split_once(':') else {
                    continue;
                };
                let var_name = raw_name.trim();
                if var_name.len() < 2 {
                    continue;
                }
                let value = raw_value.trim().trim_end_matches(';').trim();
                let lower_var = var_name.to_ascii_lowercase();
                let container = if lower_var.contains("color")
                    || lower_var.contains("colour")
                    || value.starts_with('#')
                {
                    category("brand colors", index + 1);
                    Some("brand colors")
                } else if lower_var.contains("font") || lower_var.contains("type") {
                    category("typography", index + 1);
                    Some("typography")
                } else {
                    Some("css variables")
                };
                let name = format!("var {var_name}");
                tokens.insert(
                    name.clone(),
                    token(name, "css_variable", index + 1, container),
                );
                if let Some(cat) = container {
                    let qualified = format!("{cat} {var_name}");
                    if !tokens.contains_key(&qualified) {
                        tokens.insert(
                            qualified.clone(),
                            token(qualified, "design_token", index + 1, Some(cat)),
                        );
                    }
                }
                let value_trimmed =
                    value.trim_matches(|ch: char| !ch.is_ascii_alphanumeric() && ch != '#');
                if value_trimmed.starts_with('#')
                    && (4..=9).contains(&value_trimmed.len())
                    && value_trimmed[1..].chars().all(|ch| ch.is_ascii_hexdigit())
                {
                    category("brand colors", index + 1);
                    let name = format!("brand colors {value_trimmed}");
                    tokens.entry(name.clone()).or_insert_with(|| {
                        token(name, "design_token", index + 1, Some("brand colors"))
                    });
                }
            }
        }
        if name_lower.contains("tailwind.config") {
            for (index, line) in text.lines().enumerate() {
                let lower = line.trim().to_ascii_lowercase();
                if lower.contains("fontfamily") || lower.contains("font-family") {
                    category("typography", index + 1);
                }
            }
            // Parse the colors object properly: flat hex values and nested
            // shade scales are different token shapes, and a flat color must not
            // masquerade as `name-500`.
            for (key, hex) in parse_tailwind_colors(&text) {
                category("brand colors", 1);
                let is_shade = key
                    .rsplit_once('-')
                    .is_some_and(|(_, shade)| shade.chars().all(|ch| ch.is_ascii_digit()));
                let kind = if is_shade {
                    "design_shade"
                } else {
                    "design_token"
                };
                let name = format!("brand colors {key}");
                tokens
                    .entry(name.clone())
                    .or_insert_with(|| token(name, kind, 1, Some("brand colors")));
                let hex_name = format!("brand colors {hex}");
                tokens
                    .entry(hex_name.clone())
                    .or_insert_with(|| token(hex_name, "design_token", 1, Some("brand colors")));
            }
        }
        if name_lower.ends_with(".css") {
            // Manual CSS color overrides are design facts too: record the hex
            // so the graph can point out duplication against the theme.
            for (index, line) in text.lines().enumerate() {
                if line.trim_start().starts_with("--") {
                    continue;
                }
                for hex in find_hex_colors(line) {
                    category("brand colors", index + 1);
                    let name = format!("brand colors {hex}");
                    tokens.entry(name.clone()).or_insert_with(|| {
                        token(name, "design_token", index + 1, Some("brand colors"))
                    });
                }
            }
        }
        if name_lower.ends_with(".html") || name_lower.ends_with(".tsx") {
            let lower = text.to_ascii_lowercase();
            if lower.contains("<meta") && (lower.contains("description") || lower.contains("title"))
            {
                category("seo metadata", 1);
            }
        }
    }

    let mut symbols: Vec<ExtractedSymbol> = Vec::new();
    symbols.extend(categories.values().cloned());
    symbols.extend(tokens.into_values());
    symbols
}

/// Hex colors in a line, e.g. `#22c55e` or `#8B5A2B`.
fn find_hex_colors(line: &str) -> Vec<String> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            let len = i - start - 1;
            if matches!(len, 3 | 4 | 6 | 8) {
                out.push(line[start..i].to_string());
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Index just past a `{` at `open`, matching nested braces and skipping strings.
fn matching_brace(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut i = open;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let byte = bytes[i];
        if let Some(q) = quote {
            if byte == b'\\' {
                i += 2;
                continue;
            }
            if byte == q {
                quote = None;
            }
        } else {
            match byte {
                b'"' | b'\'' | b'`' => quote = Some(byte),
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

/// Split an object body on top-level commas, keeping nested braces/strings intact.
fn split_top_level(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let byte = bytes[i];
        if let Some(q) = quote {
            if byte == b'\\' {
                i += 2;
                continue;
            }
            if byte == q {
                quote = None;
            }
        } else {
            match byte {
                b'"' | b'\'' | b'`' => quote = Some(byte),
                b'{' => depth += 1,
                b'}' => depth -= 1,
                b',' if depth == 0 => {
                    out.push(&text[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

fn parse_color_entries(body: &str, prefix: &str, out: &mut BTreeMap<String, String>) {
    for entry in split_top_level(body) {
        let Some((key, value)) = entry.split_once(':') else {
            continue;
        };
        let key = key
            .trim()
            .trim_matches(|ch: char| ch == '"' || ch == '\'' || ch == '`');
        if key.is_empty()
            || key.contains('/')
            || key.contains(' ')
            || key.starts_with("//")
            || key.starts_with('*')
        {
            continue;
        }
        let value = value.trim().trim_end_matches(',').trim();
        let full = if key.eq_ignore_ascii_case("DEFAULT") {
            prefix.to_string()
        } else if prefix.is_empty() {
            key.to_string()
        } else {
            format!("{prefix}-{key}")
        };
        if value.starts_with('{') {
            if let Some(end) = matching_brace(value.as_bytes(), 0) {
                let inner = &value[1..end];
                let child_prefix = if prefix.is_empty() {
                    key.to_string()
                } else if key.eq_ignore_ascii_case("DEFAULT") {
                    prefix.to_string()
                } else {
                    format!("{prefix}-{key}")
                };
                parse_color_entries(inner, &child_prefix, out);
            }
        } else if let Some(hex) = find_hex_colors(value).into_iter().next() {
            if !full.is_empty() {
                out.insert(full, hex);
            }
        }
    }
}

/// Every `colors: { ... }` object in a Tailwind config, flat and nested.
fn parse_tailwind_colors(text: &str) -> BTreeMap<String, String> {
    let bytes = text.as_bytes();
    let mut out = BTreeMap::new();
    let mut search = 0usize;
    while let Some(found) = text[search..].find("colors") {
        let index = search + found;
        let boundary_before =
            index == 0 || !(bytes[index - 1].is_ascii_alphanumeric() || bytes[index - 1] == b'_');
        let mut cursor = index + "colors".len();
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        let mut ok = boundary_before && bytes.get(cursor) == Some(&b':');
        if ok {
            cursor += 1;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            ok = bytes.get(cursor) == Some(&b'{');
        }
        if ok && let Some(end) = matching_brace(bytes, cursor) {
            parse_color_entries(&text[cursor + 1..end], "", &mut out);
            search = end + 1;
        } else {
            search = index + "colors".len();
        }
    }
    out
}

fn collect_design_files(dir: &Path, depth: usize, out: &mut Vec<std::path::PathBuf>) {
    if depth > 4 || out.len() >= 80 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if matches!(
                name.as_str(),
                "node_modules" | "target" | ".git" | ".memnoth" | "dist" | "build"
            ) {
                continue;
            }
            collect_design_files(&path, depth + 1, out);
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let design_file = lower.ends_with(".css")
            || lower.contains("tailwind.config")
            || lower.ends_with("index.html");
        if design_file {
            out.push(path);
        }
    }
}

/// Replace the synthetic design rows in `graph` with the current extraction.
pub(crate) fn upsert(graph: &Graph, root: &Path) -> anyhow::Result<usize> {
    let symbols = extract(root);
    graph.delete_file(DESIGN_PATH)?;
    if symbols.is_empty() {
        return Ok(0);
    }
    let bytes: i64 = symbols.iter().map(|symbol| symbol.name.len() as i64).sum();
    let now = memnoth_engine::now_ms();
    graph.upsert_file(DESIGN_PATH, "design", bytes, now, symbols.len() as i64)?;
    graph.insert_symbols(DESIGN_PATH, &symbols)?;
    let refs: Vec<(String, usize, Option<String>)> = symbols
        .iter()
        .map(|symbol| (symbol.name.clone(), symbol.line, symbol.container.clone()))
        .collect();
    graph.insert_refs(DESIGN_PATH, &refs)?;
    Ok(symbols.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_css_tokens_tailwind_colors_and_the_brief() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("globals.css"),
            ":root {\n  --color-primary: #22c55e;\n  --font-sans: Inter;\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("tailwind.config.ts"),
            "export default { theme: { colors: { brand: \"#112233\" } } }\n",
        )
        .unwrap();
        crate::design_brief::save_brief_file(
            dir.path(),
            "Bold palette. Use Inter typography. Add SEO metadata.",
        )
        .unwrap();
        let symbols = extract(dir.path());
        let names: Vec<&str> = symbols.iter().map(|symbol| symbol.name.as_str()).collect();
        for expected in [
            "brand colors",
            "typography",
            "seo metadata",
            "var --color-primary",
            "var --font-sans",
        ] {
            assert!(names.contains(&expected), "missing {expected}: {names:?}");
        }
        assert!(
            names.iter().any(|name| name.contains("#22c55e")),
            "{names:?}"
        );
    }

    #[test]
    fn tailwind_flat_and_nested_shade_tokens_are_distinct_and_linked() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("tailwind.config.ts"),
            "export default {\n  theme: {\n    extend: {\n      colors: {\n        primary: { 500: \"#8B5A2B\" },\n        secondary: \"#6B8E23\",\n      },\n    },\n  },\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("globals.css"),
            ":root {\n  --color-primary: #8B5A2B;\n}\nh1-h6 { color: #8B5A2B; }\n",
        )
        .unwrap();
        let symbols = extract(dir.path());
        let names: Vec<&str> = symbols.iter().map(|symbol| symbol.name.as_str()).collect();
        assert!(names.contains(&"brand colors primary-500"), "{names:?}");
        assert!(names.contains(&"brand colors secondary"), "{names:?}");
        assert!(
            !names.contains(&"brand colors secondary-500"),
            "a flat hex color has no shade scale: {names:?}"
        );
        assert!(names.contains(&"brand colors #8B5A2B"), "{names:?}");
        assert!(names.contains(&"brand colors #6B8E23"), "{names:?}");
        assert!(names.contains(&"var --color-primary"), "{names:?}");
        let shade = symbols
            .iter()
            .find(|symbol| symbol.name == "brand colors primary-500")
            .unwrap();
        assert_eq!(shade.kind, "design_shade");
        assert_eq!(shade.container.as_deref(), Some("brand colors"));
    }
}
