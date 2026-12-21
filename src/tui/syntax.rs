//! A small, quiet syntax tint for inline code previews.
//!
//! This is deliberately not a full parser: it is a line scanner that colours
//! comments, strings, numbers, keywords and (for HTML) tag and attribute names
//! from the same semantic [`Tokens`] every other surface uses. Plain mode
//! returns unstyled spans, so NO_COLOR and screen readers keep the words and
//! the code's own punctuation.

use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use crate::tui::theme::Tokens;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    Html,
    Css,
    Js,
    Rust,
    Python,
    Json,
    Sh,
    Other,
}

fn language(path: &str) -> Lang {
    let ext = path
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" | "xhtml" | "xml" | "svg" | "vue" | "svelte" | "astro" => Lang::Html,
        "css" | "scss" | "sass" | "less" => Lang::Css,
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" => Lang::Js,
        "rs" => Lang::Rust,
        "py" | "pyi" => Lang::Python,
        "json" | "jsonc" => Lang::Json,
        "sh" | "bash" | "zsh" => Lang::Sh,
        _ => Lang::Other,
    }
}

fn is_keyword(lang: Lang, word: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            word,
            "as" | "async"
                | "await"
                | "break"
                | "const"
                | "continue"
                | "crate"
                | "dyn"
                | "else"
                | "enum"
                | "extern"
                | "false"
                | "fn"
                | "for"
                | "if"
                | "impl"
                | "in"
                | "let"
                | "loop"
                | "match"
                | "mod"
                | "move"
                | "mut"
                | "pub"
                | "ref"
                | "return"
                | "self"
                | "Self"
                | "static"
                | "struct"
                | "super"
                | "trait"
                | "true"
                | "type"
                | "unsafe"
                | "use"
                | "where"
                | "while"
        ),
        Lang::Js => matches!(
            word,
            "async"
                | "await"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "continue"
                | "default"
                | "delete"
                | "do"
                | "else"
                | "export"
                | "extends"
                | "false"
                | "finally"
                | "for"
                | "from"
                | "function"
                | "if"
                | "import"
                | "in"
                | "instanceof"
                | "let"
                | "new"
                | "null"
                | "of"
                | "return"
                | "switch"
                | "this"
                | "throw"
                | "true"
                | "try"
                | "typeof"
                | "undefined"
                | "var"
                | "while"
                | "yield"
        ),
        Lang::Python => matches!(
            word,
            "False"
                | "None"
                | "True"
                | "and"
                | "as"
                | "assert"
                | "async"
                | "await"
                | "break"
                | "class"
                | "continue"
                | "def"
                | "del"
                | "elif"
                | "else"
                | "except"
                | "finally"
                | "for"
                | "from"
                | "global"
                | "if"
                | "import"
                | "in"
                | "is"
                | "lambda"
                | "nonlocal"
                | "not"
                | "or"
                | "pass"
                | "raise"
                | "return"
                | "try"
                | "while"
                | "with"
                | "yield"
        ),
        Lang::Json => matches!(word, "true" | "false" | "null"),
        Lang::Sh => matches!(
            word,
            "case"
                | "do"
                | "done"
                | "elif"
                | "else"
                | "esac"
                | "fi"
                | "for"
                | "function"
                | "if"
                | "in"
                | "then"
                | "until"
                | "while"
        ),
        Lang::Html | Lang::Css | Lang::Other => false,
    }
}

fn push(spans: &mut Vec<Span<'static>>, text: &str, style: Style) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut()
        && last.style == style
    {
        last.content.to_mut().push_str(text);
        return;
    }
    spans.push(Span::styled(text.to_string(), style));
}

fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || ch == '$'
}

fn is_ident(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '$' || ch == '-'
}

/// Tint one line of source. `path` chooses the small language table; `plain`
/// removes every colour so the code reads as text.
pub fn highlight(line: &str, path: &str, tokens: &Tokens, plain: bool) -> Vec<Span<'static>> {
    if plain {
        return vec![Span::raw(line.to_string())];
    }
    let lang = language(path);
    let base = Style::default().fg(tokens.text);
    let keyword = Style::default().fg(tokens.accent);
    let string = Style::default().fg(tokens.success);
    let number = Style::default().fg(tokens.warning);
    let comment = Style::default()
        .fg(tokens.muted)
        .add_modifier(Modifier::ITALIC);
    let tag = Style::default().fg(tokens.accent);
    let attr = Style::default().fg(tokens.warning);
    let punct = Style::default().fg(tokens.muted);

    let chars: Vec<char> = line.chars().collect();
    let mut spans = Vec::new();
    let mut i = 0usize;
    let mut in_tag = false;

    while i < chars.len() {
        let ch = chars[i];

        // Comments are line-local; a multi-line block comment is re-read per
        // line, which is enough for a calm preview and never mis-colours a
        // following line as code inside a comment.
        if lang == Lang::Html && chars[i..].starts_with(&['<', '!', '-', '-']) {
            let rest: String = chars[i..].iter().collect();
            push(&mut spans, &rest, comment);
            break;
        }
        if matches!(lang, Lang::Js | Lang::Rust) && chars[i..].starts_with(&['/', '/']) {
            let rest: String = chars[i..].iter().collect();
            push(&mut spans, &rest, comment);
            break;
        }
        if matches!(lang, Lang::Css)
            && chars[i..].starts_with(&['/', '*'])
            && let Some(end) = find_block_end(&chars, i)
        {
            let rest: String = chars[i..end].iter().collect();
            push(&mut spans, &rest, comment);
            i = end;
            continue;
        }
        if matches!(lang, Lang::Python | Lang::Sh) && ch == '#' {
            let rest: String = chars[i..].iter().collect();
            push(&mut spans, &rest, comment);
            break;
        }

        // Strings (single, double and JS template literals).
        if ch == '"' || ch == '\'' || (lang == Lang::Js && ch == '`') {
            let start = i;
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' {
                    i += 2;
                    continue;
                }
                if chars[i] == ch {
                    i += 1;
                    break;
                }
                i += 1;
            }
            let end = i.min(chars.len());
            let text: String = chars[start..end].iter().collect();
            push(&mut spans, &text, string);
            continue;
        }

        // Numbers, including simple decimal / hex / suffix forms. In CSS a
        // `#abc` colour follows the same tint.
        if ch.is_ascii_digit()
            || (lang == Lang::Css
                && ch == '#'
                && chars.get(i + 1).is_some_and(char::is_ascii_hexdigit))
        {
            let start = i;
            i += 1;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || matches!(chars[i], '.' | '_' | 'x' | 'X'))
            {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            push(&mut spans, &text, number);
            continue;
        }

        // HTML tags and names get their own quiet colours; attributes stay
        // separable from ordinary identifiers by the following `=`.
        if lang == Lang::Html && ch == '<' {
            let start = i;
            i += 1;
            if chars.get(i) == Some(&'/') || chars.get(i) == Some(&'!') {
                i += 1;
            }
            let name_start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '-') {
                i += 1;
            }
            let prefix: String = chars[start..name_start].iter().collect();
            push(&mut spans, &prefix, punct);
            if i > name_start {
                let name: String = chars[name_start..i].iter().collect();
                push(&mut spans, &name, tag);
            }
            in_tag = true;
            continue;
        }
        if lang == Lang::Html && ch == '>' {
            push(&mut spans, ">", punct);
            in_tag = false;
            i += 1;
            continue;
        }

        if is_ident_start(ch) {
            let start = i;
            i += 1;
            while i < chars.len() && is_ident(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let style = if is_keyword(lang, &word) {
                keyword
            } else if lang == Lang::Html && in_tag {
                let mut look = i;
                while look < chars.len() && chars[look].is_whitespace() {
                    look += 1;
                }
                if chars.get(look) == Some(&'=') {
                    attr
                } else {
                    tag
                }
            } else {
                base
            };
            push(&mut spans, &word, style);
            continue;
        }

        let style = if lang == Lang::Html && in_tag && matches!(ch, '=' | '/' | '"' | '\'') {
            punct
        } else {
            base
        };
        let mut buf = [0u8; 4];
        push(&mut spans, ch.encode_utf8(&mut buf), style);
        i += 1;
    }

    if spans.is_empty() {
        spans.push(Span::styled(String::new(), base));
    }
    spans
}

fn find_block_end(chars: &[char], start: usize) -> Option<usize> {
    let mut i = start + 2;
    while i + 1 < chars.len() {
        if chars[i] == '*' && chars[i + 1] == '/' {
            return Some(i + 2);
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::theme::Palette;

    #[test]
    fn plain_mode_sets_no_foreground() {
        let tokens = Tokens::for_palette(Palette::Dark);
        let spans = highlight("let x = \"hi\";", "src/a.rs", &tokens, true);
        assert!(spans.iter().all(|span| span.style.fg.is_none()));
        assert_eq!(
            spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>(),
            "let x = \"hi\";"
        );
    }

    #[test]
    fn keywords_strings_and_comments_use_tokens() {
        let tokens = Tokens::for_palette(Palette::Dark);
        let spans = highlight("let x = 1; // note", "src/a.rs", &tokens, false);
        let all: String = spans.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(all, "let x = 1; // note");
        assert!(
            spans
                .iter()
                .any(|span| span.content == "let" && span.style.fg == Some(tokens.accent))
        );
        assert!(
            spans
                .iter()
                .any(|span| span.content == "1" && span.style.fg == Some(tokens.warning))
        );
        assert!(spans.iter().any(|span| span.content.contains("// note")
            && span.style.fg == Some(tokens.muted)));
    }

    #[test]
    fn html_tags_attributes_and_strings_are_distinct() {
        let tokens = Tokens::for_palette(Palette::Dark);
        let spans = highlight("<div class=\"hero\">hi</div>", "car2.html", &tokens, false);
        let all: String = spans.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(all, "<div class=\"hero\">hi</div>");
        assert!(
            spans
                .iter()
                .any(|span| span.content == "div" && span.style.fg == Some(tokens.accent))
        );
        assert!(
            spans
                .iter()
                .any(|span| span.content == "class" && span.style.fg == Some(tokens.warning))
        );
        assert!(
            spans
                .iter()
                .any(|span| span.content == "\"hero\"" && span.style.fg == Some(tokens.success))
        );
    }
}
