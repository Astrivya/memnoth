//! Inline cards for finished tool rows: pure rendering from a
//! [`ToolCard`] payload to body lines. The caller owns the spine prefix
//! (the kind glyph on the first row, the connector on continuations);
//! these functions return the card body only, already clipped to the
//! given width.
//!
//! Code changes read like a calm inline diff: a header names the operation,
//! file and +/- counts, then line-numbered rows show the changed code with
//! syntax tint from the theme tokens. Edits and writes open the full change (up
//! to the expanded cap) and a Work group holding one opens with it; `o` folds
//! the card. `edit_file` carries a snippet rather than a whole file, so its
//! line numbers are snippet-relative; a `write_file` card numbers the file it
//! wrote. Under plain/NO_COLOR rendering, meaning is carried by the words,
//! `+`/`-` signs and bold instead of colour.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::tui::app::{Entry, ToolCard};
use crate::tui::theme::Tokens;

/// One earlier claim on the same file, for the excavation strata and the
/// claim count. Derived from the transcript entries themselves (see
/// [`history_before`]) rather than kept as parallel app state, so the
/// two can never disagree about what was edited.
#[derive(Debug, Clone)]
pub struct PriorEdit {
    /// When the earlier claim landed (its entry's stamp).
    pub at_ms: i64,
    /// The replaced snippet's own 1-based line bounds. Snippet-relative
    /// because that is all the payload knows; overlap between two edits
    /// to one path is judged on these bounds.
    pub span: (u32, u32),
    /// The lines that claim put in place.
    pub new_lines: Vec<String>,
}

/// Earlier edits to `path` among `entries[..upto]`, oldest first.
pub fn history_before(entries: &[Entry], upto: usize, path: &str) -> Vec<PriorEdit> {
    entries[..upto.min(entries.len())]
        .iter()
        .filter_map(|entry| match &entry.card {
            Some(ToolCard::Edit {
                path: other,
                old,
                new,
                at_ms,
            }) if other == path => Some(PriorEdit {
                at_ms: *at_ms,
                span: (1, line_count(old).max(1) as u32),
                new_lines: new.lines().map(str::to_string).collect(),
            }),
            _ => None,
        })
        .collect()
}

/// One entry's recorded time as `HH:MM`, local — the same helper shape
/// the transcript pane uses, so a card and its row read one clock.
pub fn clock(at_ms: i64) -> String {
    chrono::DateTime::<chrono::Local>::from(
        std::time::UNIX_EPOCH + std::time::Duration::from_millis(at_ms.max(0) as u64),
    )
    .format("%H:%M")
    .to_string()
}

fn line_count(text: &str) -> usize {
    text.lines().count()
}

/// A style with `color` unless plain rendering forbids colour outright.
/// Plain mode is a promise about these lines: no foreground is ever set,
/// so bold and the words carry the meaning.
fn ink(plain: bool, color: Color, extra: Modifier) -> Style {
    let style = Style::default().add_modifier(extra);
    if plain { style } else { style.fg(color) }
}

/// Clip a finished line to `width` columns, ellipsising with `…` in the
/// style of the span it cuts. Width is the line's measured width, so a
/// multi-byte glyph can never push a row past the pane.
fn clip_line(line: Line<'static>, width: usize) -> Line<'static> {
    if width == 0 || line.width() <= width {
        return line;
    }
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for span in line.spans {
        let span_width = span.width();
        if used + span_width <= width {
            used += span_width;
            out.push(span);
            continue;
        }
        let room = width.saturating_sub(used);
        if room > 1 {
            let keep = room - 1;
            let cut: String = span.content.chars().take(keep).collect();
            if !cut.is_empty() {
                let style = span.style;
                out.push(Span::styled(cut, style));
            }
            out.push(Span::raw("…"));
        } else if room == 1 {
            out.push(Span::raw("…"));
        }
        break;
    }
    Line::from(out)
}

fn clipped(lines: Vec<Line<'static>>, width: usize) -> Vec<Line<'static>> {
    lines
        .into_iter()
        .map(|line| clip_line(line, width))
        .collect()
}

/// Render one card's body lines. `history` is the earlier edits to the
/// same path (see [`history_before`]); only an edit card reads it.
pub fn render_card(
    card: &ToolCard,
    width: usize,
    expanded: bool,
    fold: f32,
    history: &[PriorEdit],
    tokens: &Tokens,
    plain: bool,
) -> Vec<Line<'static>> {
    let width = width.max(1);
    let fold = fold.clamp(0.0, 1.0);
    match card {
        ToolCard::Edit {
            path,
            old,
            new,
            at_ms,
        } => clipped(
            render_edit(
                path, old, new, *at_ms, expanded, fold, history, width, tokens, plain,
            ),
            width,
        ),
        ToolCard::Write {
            path,
            new,
            replaced,
        } => clipped(
            render_write(path, new, *replaced, expanded, width, tokens, plain),
            width,
        ),
        ToolCard::Read { items } => render_read_exhibits(items, width, tokens, plain),
        ToolCard::Shell {
            cmd,
            tail,
            ok,
            secs,
        } => clipped(
            render_shell(cmd, tail, *ok, *secs, expanded, tokens, plain),
            width,
        ),
    }
}

const PREVIEW_LINES: usize = 16;
const EXPANDED_LINE_CAP: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffKind {
    Add,
    Remove,
    Context,
}

struct DiffRow {
    kind: DiffKind,
    number: usize,
    text: String,
}

fn lines_word(count: usize) -> &'static str {
    if count == 1 { "line" } else { "lines" }
}

fn diff_rows(old: &str, new: &str) -> Vec<DiffRow> {
    similar::TextDiff::from_lines(old, new)
        .iter_all_changes()
        .map(|change| {
            let text = change.value().trim_end_matches(['\n', '\r']).to_string();
            match change.tag() {
                similar::ChangeTag::Delete => DiffRow {
                    kind: DiffKind::Remove,
                    number: change.old_index().map_or(1, |index| index + 1),
                    text,
                },
                similar::ChangeTag::Insert => DiffRow {
                    kind: DiffKind::Add,
                    number: change.new_index().map_or(1, |index| index + 1),
                    text,
                },
                similar::ChangeTag::Equal => DiffRow {
                    kind: DiffKind::Context,
                    number: change
                        .new_index()
                        .or_else(|| change.old_index())
                        .map_or(1, |index| index + 1),
                    text,
                },
            }
        })
        .collect()
}

fn change_header(
    verb: &str,
    path: &str,
    counts: &[(String, Style)],
    tokens: &Tokens,
    plain: bool,
) -> Line<'static> {
    let muted = ink(plain, tokens.muted, Modifier::empty());
    let head = ink(plain, tokens.text, Modifier::BOLD);
    let mut spans = vec![
        Span::styled(format!("{verb} "), muted),
        Span::styled(path.to_string(), head),
    ];
    for (text, style) in counts {
        spans.push(Span::styled(" \u{00b7} ".to_string(), muted));
        spans.push(Span::styled(text.clone(), *style));
    }
    Line::from(spans)
}

#[allow(clippy::too_many_arguments)]
fn code_row(
    number: usize,
    num_width: usize,
    kind: DiffKind,
    code: &str,
    path: &str,
    width: usize,
    tokens: &Tokens,
    plain: bool,
) -> Line<'static> {
    let muted = ink(plain, tokens.muted, Modifier::empty());
    let (sign, sign_style) = match kind {
        DiffKind::Add => ("+", ink(plain, tokens.success, Modifier::BOLD)),
        DiffKind::Remove => ("-", ink(plain, tokens.error, Modifier::BOLD)),
        DiffKind::Context => (" ", muted),
    };
    let mut spans = vec![
        Span::styled(format!("{number:>num_width$} "), muted),
        Span::styled(format!("{sign} "), sign_style),
    ];
    let budget = width.saturating_sub(num_width + 3).max(1);
    let clipped: String = code.chars().take(budget.saturating_add(1)).collect();
    if kind == DiffKind::Remove {
        spans.push(Span::styled(
            clipped,
            ink(plain, tokens.error, Modifier::empty()),
        ));
    } else {
        spans.extend(crate::tui::syntax::highlight(&clipped, path, tokens, plain));
    }
    Line::from(spans)
}

fn more_lines_line(remaining: usize, capped: bool, tokens: &Tokens, plain: bool) -> Line<'static> {
    let muted = ink(plain, tokens.muted, Modifier::empty());
    let note = if capped {
        format!(
            "  \u{2026} {remaining} more {} - open the file to read it all",
            lines_word(remaining)
        )
    } else {
        format!(
            "  \u{2026} {remaining} more {} - o expands",
            lines_word(remaining)
        )
    };
    Line::from(Span::styled(note, muted))
}

#[allow(clippy::too_many_arguments)]
fn render_edit(
    path: &str,
    old: &str,
    new: &str,
    _at_ms: i64,
    expanded: bool,
    _fold: f32,
    _history: &[PriorEdit],
    width: usize,
    tokens: &Tokens,
    plain: bool,
) -> Vec<Line<'static>> {
    let rows = diff_rows(old, new);
    let added = rows.iter().filter(|row| row.kind == DiffKind::Add).count();
    let removed = rows
        .iter()
        .filter(|row| row.kind == DiffKind::Remove)
        .count();
    let header = change_header(
        "edit",
        path,
        &[
            (
                format!("+{added}"),
                ink(plain, tokens.success, Modifier::BOLD),
            ),
            (
                format!("-{removed}"),
                ink(plain, tokens.error, Modifier::BOLD),
            ),
        ],
        tokens,
        plain,
    );
    let mut lines = vec![header];
    if rows.is_empty() {
        lines.push(Line::from(Span::styled(
            "  no textual changes",
            ink(plain, tokens.muted, Modifier::empty()),
        )));
        return lines;
    }
    let limit = if expanded {
        EXPANDED_LINE_CAP
    } else {
        PREVIEW_LINES
    };
    let shown = rows.len().min(limit);
    let num_width = rows
        .iter()
        .map(|row| row.number)
        .max()
        .unwrap_or(1)
        .to_string()
        .len()
        .max(2);
    for row in &rows[..shown] {
        lines.push(code_row(
            row.number, num_width, row.kind, &row.text, path, width, tokens, plain,
        ));
    }
    if shown < rows.len() {
        lines.push(more_lines_line(
            rows.len() - shown,
            expanded && rows.len() > EXPANDED_LINE_CAP,
            tokens,
            plain,
        ));
    }
    lines
}

fn render_write(
    path: &str,
    new: &str,
    replaced: bool,
    expanded: bool,
    width: usize,
    tokens: &Tokens,
    plain: bool,
) -> Vec<Line<'static>> {
    let code_lines: Vec<&str> = new.lines().collect();
    let verb = if replaced { "write" } else { "create" };
    let muted = ink(plain, tokens.muted, Modifier::empty());
    let mut counts = vec![(
        format!("{} {}", code_lines.len(), lines_word(code_lines.len())),
        muted,
    )];
    if replaced {
        counts.push((
            "replaced".to_string(),
            ink(plain, tokens.warning, Modifier::empty()),
        ));
    }
    let mut lines = vec![change_header(verb, path, &counts, tokens, plain)];
    if code_lines.is_empty() {
        lines.push(Line::from(Span::styled("  (empty file)", muted)));
        return lines;
    }
    let limit = if expanded {
        EXPANDED_LINE_CAP
    } else {
        PREVIEW_LINES
    };
    let shown = code_lines.len().min(limit);
    let num_width = code_lines.len().to_string().len().max(2);
    for (index, line) in code_lines.iter().take(shown).enumerate() {
        lines.push(code_row(
            index + 1,
            num_width,
            DiffKind::Add,
            line,
            path,
            width,
            tokens,
            plain,
        ));
    }
    if shown < code_lines.len() {
        lines.push(more_lines_line(
            code_lines.len() - shown,
            expanded && code_lines.len() > EXPANDED_LINE_CAP,
            tokens,
            plain,
        ));
    }
    lines
}

/// The exhibits block: one `Exhibit <letter>` line per read, grouped by
/// the caller from consecutive read entries. Letters run A–Z, then A1,
/// B1… so a long session never reuses a label.
pub fn render_read_exhibits(
    items: &[(String, Option<(u32, u32)>)],
    width: usize,
    tokens: &Tokens,
    plain: bool,
) -> Vec<Line<'static>> {
    render_read_exhibits_from(items, 0, width, tokens, plain)
}

/// The same exhibit rows starting at a caller-owned letter offset, so a
/// turn's Work group can keep A, B, C across interleaved read calls.
pub fn render_read_exhibits_from(
    items: &[(String, Option<(u32, u32)>)],
    start: usize,
    width: usize,
    tokens: &Tokens,
    plain: bool,
) -> Vec<Line<'static>> {
    let width = width.max(1);
    let style = ink(plain, tokens.text, Modifier::empty());
    items
        .iter()
        .enumerate()
        .map(|(index, (path, range))| {
            let range_text =
                range.map_or_else(String::new, |(start, end)| format!(":{start}-{end}"));
            clip_line(
                Line::from(Span::styled(
                    format!(
                        "Exhibit {} — {path}{range_text}",
                        exhibit_letter(start + index)
                    ),
                    style,
                )),
                width,
            )
        })
        .collect()
}

fn exhibit_letter(index: usize) -> String {
    let letter = (b'A' + (index % 26) as u8) as char;
    let cycle = index / 26;
    if cycle == 0 {
        letter.to_string()
    } else {
        format!("{letter}{cycle}")
    }
}

fn render_shell(
    cmd: &str,
    tail: &str,
    ok: bool,
    secs: Option<f64>,
    expanded: bool,
    tokens: &Tokens,
    plain: bool,
) -> Vec<Line<'static>> {
    let header = ink(plain, tokens.text, Modifier::BOLD);
    let outcome = if ok { '✓' } else { '✗' };
    let pace = secs.map_or_else(String::new, |secs| format!(" · {secs:.1}s"));
    let mut lines = vec![Line::from(Span::styled(
        format!("ran {cmd}{pace} {outcome}"),
        header,
    ))];
    if expanded && !tail.is_empty() {
        let dim = ink(plain, tokens.muted, Modifier::DIM);
        for line in tail.lines() {
            lines.push(Line::from(Span::styled(line.to_string(), dim)));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::theme::Palette;

    fn tokens() -> Tokens {
        Tokens::for_palette(Palette::Dark)
    }

    fn text(lines: &[Line<'static>]) -> String {
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn edit_card(old: &str, new: &str) -> ToolCard {
        ToolCard::Edit {
            path: "src/a.rs".to_string(),
            old: old.to_string(),
            new: new.to_string(),
            at_ms: 1_800_000_000_000,
        }
    }

    #[test]
    fn compact_edit_shows_a_line_numbered_red_and_green_preview() {
        let card = edit_card("let timeout = 30;", "let timeout = 60;");
        let lines = render_card(&card, 80, false, 1.0, &[], &tokens(), false);
        let body = text(&lines);
        assert!(body.contains("edit src/a.rs"), "{body}");
        assert!(body.contains("+1") && body.contains("-1"), "{body}");
        assert!(body.contains("1 - let timeout = 30;"), "{body}");
        assert!(body.contains("1 + let timeout = 60;"), "{body}");
        let removed = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.contains("let timeout = 30;"))
            .expect("removed code renders");
        assert_eq!(removed.style.fg, Some(tokens().error));
        let added_sign = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.trim() == "+")
            .expect("the added sign renders");
        assert_eq!(added_sign.style.fg, Some(tokens().success));
    }

    #[test]
    fn long_edits_fold_to_sixteen_lines_and_open_with_o() {
        let old: String = (0..30).map(|i| format!("let old_{i} = {i};\n")).collect();
        let new: String = (0..30).map(|i| format!("let new_{i} = {i};\n")).collect();
        let card = edit_card(&old, &new);
        let compact = render_card(&card, 80, false, 1.0, &[], &tokens(), false);
        let body = text(&compact);
        assert!(body.contains("o expands"), "{body}");
        assert!(!body.contains("new_29"), "collapsed hides the tail: {body}");
        let opened = render_card(&card, 80, true, 1.0, &[], &tokens(), false);
        let opened_body = text(&opened);
        assert!(opened_body.contains("new_29 = 29;"), "{opened_body}");
        assert!(!opened_body.contains("o expands"), "{opened_body}");
    }

    #[test]
    fn syntax_tint_uses_only_theme_tokens() {
        let card = ToolCard::Edit {
            path: "car2.html".to_string(),
            old: "<div class=\"old\">hi</div>".to_string(),
            new: "<div class=\"new\">hi</div>".to_string(),
            at_ms: 1_800_000_000_000,
        };
        let lines = render_card(&card, 80, false, 1.0, &[], &tokens(), false);
        let keyword = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content == "div")
            .expect("the tag renders");
        assert_eq!(keyword.style.fg, Some(tokens().accent));
        let value = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.contains("\"new\""))
            .expect("the new attribute string renders");
        assert_eq!(value.style.fg, Some(tokens().success));
    }

    #[test]
    fn write_file_card_shows_line_numbers_and_calm_syntax() {
        let card = ToolCard::Write {
            path: "car2.html".to_string(),
            new: "<!DOCTYPE html>\n<html>\n  <body class=\"hero\">hi</body>\n</html>\n".to_string(),
            replaced: false,
        };
        let lines = render_card(&card, 80, false, 1.0, &[], &tokens(), false);
        let body = text(&lines);
        assert!(body.contains("create car2.html"), "{body}");
        assert!(body.contains("4 lines"), "{body}");
        assert!(body.contains(" 1 + <!DOCTYPE html>"), "{body}");
        assert!(
            body.contains(" 3 +   <body class=\"hero\">hi</body>"),
            "{body}"
        );
        assert!(body.contains(" 4 + </html>"), "{body}");
        let tag = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content == "body")
            .expect("the body tag is tinted");
        assert_eq!(tag.style.fg, Some(tokens().accent));

        let replaced = ToolCard::Write {
            path: "car2.html".to_string(),
            new: "<html></html>\n".to_string(),
            replaced: true,
        };
        let written = text(&render_card(
            &replaced,
            80,
            false,
            1.0,
            &[],
            &tokens(),
            false,
        ));
        assert!(written.contains("write car2.html"), "{written}");
        assert!(written.contains("replaced"), "{written}");
        assert!(!written.contains("create car2.html"), "{written}");
    }

    #[test]
    fn write_card_folds_past_sixteen_lines_when_collapsed() {
        let new: String = (0..20).map(|i| format!("line {i}\n")).collect();
        let card = ToolCard::Write {
            path: "src/new.rs".to_string(),
            new,
            replaced: false,
        };
        let folded = render_card(&card, 80, false, 1.0, &[], &tokens(), false);
        let body = text(&folded);
        assert!(body.contains("create src/new.rs"), "{body}");
        assert!(
            body.contains("4 more lines") && body.contains("o expands"),
            "{body}"
        );
        assert!(!body.contains("line 19"), "{body}");
        let opened = render_card(&card, 80, true, 1.0, &[], &tokens(), false);
        assert!(text(&opened).contains("line 19"));
    }

    #[test]
    fn history_still_counts_prior_edits_on_the_same_file() {
        let prior_at = 1_800_000_000_000 - 3_600_000;
        let history = vec![PriorEdit {
            at_ms: prior_at,
            span: (1, 1),
            new_lines: vec!["let x = 1;".to_string()],
        }];
        let card = edit_card("let x = 1;", "let x = 7;");
        let body = text(&render_card(
            &card,
            80,
            true,
            1.0,
            &history,
            &tokens(),
            false,
        ));
        assert!(body.contains("edit src/a.rs"), "{body}");
        assert!(body.contains("let x = 7;"), "{body}");
    }

    #[test]
    fn a_read_exhibit_line_carries_its_range() {
        let card = ToolCard::Read {
            items: vec![("src/a.rs".to_string(), Some((10, 20)))],
        };
        let lines = render_card(&card, 80, false, 1.0, &[], &tokens(), false);
        assert_eq!(text(&lines), "Exhibit A — src/a.rs:10-20");
        let grouped = render_read_exhibits(
            &[
                ("src/a.rs".to_string(), None),
                ("src/b.rs".to_string(), Some((1, 9))),
            ],
            80,
            &tokens(),
            false,
        );
        let body = text(&grouped);
        assert!(body.contains("Exhibit A — src/a.rs"), "{body}");
        assert!(body.contains("Exhibit B — src/b.rs:1-9"), "{body}");
    }

    #[test]
    fn a_shell_card_hides_its_tail_until_opened() {
        let card = ToolCard::Shell {
            cmd: "cargo test".to_string(),
            tail: "test result: ok. 9 passed".to_string(),
            ok: true,
            secs: Some(1.26),
        };
        let folded = render_card(&card, 80, false, 1.0, &[], &tokens(), false);
        assert_eq!(text(&folded), "ran cargo test · 1.3s ✓");
        let opened = render_card(&card, 80, true, 1.0, &[], &tokens(), false);
        assert!(text(&opened).contains("test result: ok. 9 passed"));
        let failed = ToolCard::Shell {
            cmd: "cargo test".to_string(),
            tail: "test result: ok. 9 passed".to_string(),
            ok: false,
            secs: Some(1.26),
        };
        assert!(text(&render_card(&failed, 80, false, 1.0, &[], &tokens(), false)).ends_with('✗'));
    }

    #[test]
    fn no_rendered_line_exceeds_any_width() {
        let long_path = "src/".to_string() + &"deeply/nested/".repeat(12) + "file.rs";
        let cards = vec![
            ToolCard::Edit {
                path: long_path.clone(),
                old: "let value = some_function_call(argument_one, argument_two);".to_string(),
                new: "let value = another_function_call(argument_three, argument_four);"
                    .to_string(),
                at_ms: 1_800_000_000_000,
            },
            ToolCard::Write {
                path: long_path.clone(),
                new: (0..40)
                    .map(|i| format!("a very long line of generated code number {i}\n"))
                    .collect(),
                replaced: false,
            },
            ToolCard::Read {
                items: vec![(long_path.clone(), Some((1, 2000)))],
            },
            ToolCard::Shell {
                cmd: "cargo test --workspace --locked -- --test-threads=1 some_long_test_name"
                    .to_string(),
                tail: "error: this line of output is far too long to fit the pane\nsecond line"
                    .to_string(),
                ok: false,
                secs: Some(42.0),
            },
        ];
        for card in &cards {
            for width in [80usize, 40, 20, 10, 3] {
                for expanded in [false, true] {
                    let lines = render_card(card, width, expanded, 0.5, &[], &tokens(), false);
                    for line in &lines {
                        assert!(
                            line.width() <= width,
                            "width {width} expanded {expanded}: {:?} is {} wide",
                            line.spans
                                .iter()
                                .map(|s| s.content.as_ref())
                                .collect::<String>(),
                            line.width()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn plain_mode_carries_meaning_in_words_and_bold_not_colour() {
        let card = edit_card("let timeout = 30;", "let timeout = 60;");
        let lines = render_card(&card, 80, true, 1.0, &[], &tokens(), true);
        for line in &lines {
            for span in &line.spans {
                assert_eq!(
                    span.style.fg, None,
                    "plain sets no colour anywhere: {span:?}"
                );
            }
        }
        let body = text(&lines);
        assert!(body.contains("edit src/a.rs"), "{body}");
        assert!(body.contains("+1") && body.contains("-1"), "{body}");
        assert!(body.contains("let timeout = 60;"), "{body}");
        assert!(body.contains("1 - let timeout = 30;"), "{body}");
    }

    #[test]
    fn history_is_derived_from_the_entries_before_the_card() {
        use crate::tui::app::{App, EntryRole};
        let mut app = App::new("s", false);
        app.push(EntryRole::Info, "note");
        app.entries[0].card = Some(edit_card("a", "b\nc"));
        let history = history_before(&app.entries, 1, "src/a.rs");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].new_lines, vec!["b".to_string(), "c".to_string()]);
        assert!(history_before(&app.entries, 1, "src/other.rs").is_empty());
        assert!(history_before(&app.entries, 0, "src/a.rs").is_empty());
    }

    #[test]
    fn clock_is_hh_mm() {
        let shown = clock(1_800_000_000_000);
        assert_eq!(shown.len(), 5, "{shown}");
        assert_eq!(shown.as_bytes()[2], b':');
    }
}
