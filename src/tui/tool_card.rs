//! Case-file cards for finished tool rows: pure rendering from a
//! [`ToolCard`] payload to body lines. The caller owns the spine prefix
//! (the kind glyph on the first row, the `│` connector on continuations);
//! these functions return the card body only, already clipped to the
//! given width.
//!
//! What a card may claim is bounded by what the call carried. Line
//! numbers are the honest gap: the provider payload has none (the TUI
//! never sees the file before/after), so a span states the replaced
//! snippet's own bounds and counts rather than inventing file lines, and
//! an edit hunk shows the superseded and claiming lines with no context
//! lines around them. Under plain/NO_COLOR rendering, meaning is carried
//! by words (`was`/`superseded`, `PROV`, the fold ruler) and by bold
//! instead of colour.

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

fn emphasis_style(tokens: &Tokens, plain: bool, fold: f32) -> Style {
    let dim = if fold < 1.0 {
        Modifier::DIM
    } else {
        Modifier::empty()
    };
    ink(plain, tokens.accent, Modifier::BOLD | dim)
}

fn ghost_style(tokens: &Tokens, plain: bool, fold: f32) -> Style {
    if fold < 1.0 {
        // Solidified: the superseded belief at full weight, no cross-out.
        ink(plain, tokens.text, Modifier::empty())
    } else {
        ink(plain, tokens.muted, Modifier::DIM | Modifier::CROSSED_OUT)
    }
}

fn added_style(tokens: &Tokens, plain: bool, fold: f32) -> Style {
    let dim = if fold < 1.0 {
        Modifier::DIM
    } else {
        Modifier::empty()
    };
    ink(plain, tokens.text, dim)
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
                path, old, new, *at_ms, expanded, fold, history, tokens, plain,
            ),
            width,
        ),
        ToolCard::Write { path, new } => {
            clipped(render_write(path, new, expanded, tokens, plain), width)
        }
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

#[allow(clippy::too_many_arguments)]
fn render_edit(
    path: &str,
    old: &str,
    new: &str,
    at_ms: i64,
    expanded: bool,
    fold: f32,
    history: &[PriorEdit],
    tokens: &Tokens,
    plain: bool,
) -> Vec<Line<'static>> {
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();
    let claim = history.len() + 1;
    let header = ink(plain, tokens.text, Modifier::BOLD);
    let muted = ink(plain, tokens.muted, Modifier::empty());
    let mut lines = vec![
        Line::from(Span::styled(
            format!(
                "edit {path} · claim #{claim} · +{} −{}",
                new_lines.len(),
                old_lines.len()
            ),
            header,
        )),
        // The span the payload can honestly state: the replaced snippet's
        // own bounds and counts. File line numbers were never carried by
        // the call, so none are printed.
        Line::from(Span::styled(
            format!(
                "SPAN {path} · was {} {} → now {} {}",
                old_lines.len(),
                if old_lines.len() == 1 {
                    "line"
                } else {
                    "lines"
                },
                new_lines.len(),
                if new_lines.len() == 1 {
                    "line"
                } else {
                    "lines"
                }
            ),
            muted,
        )),
    ];

    if !old_lines.is_empty() {
        if expanded {
            let ghost = ghost_style(tokens, plain, fold);
            for line in &old_lines {
                lines.push(Line::from(Span::styled(format!("- {line}"), ghost)));
            }
        } else {
            lines.push(Line::from(Span::styled(
                format!(
                    "▓▓▓▓▓▓▓▓ ({} {} superseded)",
                    old_lines.len(),
                    if old_lines.len() == 1 {
                        "line"
                    } else {
                        "lines"
                    }
                ),
                ink(plain, tokens.muted, Modifier::DIM),
            )));
        }
    }

    let added = added_style(tokens, plain, fold);
    let emph = emphasis_style(tokens, plain, fold);
    // A collapsed card still shows the claim, folded at twelve lines like
    // a creation; the fold only decides whether the superseded text is
    // visible above it.
    let shown_new: &[&str] = if expanded || new_lines.len() <= 12 {
        &new_lines
    } else {
        &new_lines[..12]
    };
    for (index, line) in shown_new.iter().enumerate() {
        let mut spans = vec![Span::styled("+ ", added)];
        match old_lines.get(index) {
            Some(old_line) => spans.extend(word_spans(old_line, line, added, emph)),
            None => spans.push(Span::styled((*line).to_string(), added)),
        }
        lines.push(Line::from(spans));
    }
    if !expanded && new_lines.len() > 12 {
        lines.push(Line::from(Span::styled(
            format!("⋯ {} more lines", new_lines.len() - 12),
            muted,
        )));
    }

    if expanded && !old_lines.is_empty() {
        // The Time-Fold ruler: ● sits where the fold stands between the
        // superseded belief (T−1) and the current claim (T0).
        let pos = (fold * 4.0).round() as usize;
        let track: String = (0..5).map(|i| if i == pos { '●' } else { '─' }).collect();
        lines.push(Line::from(Span::styled(format!("T−1 {track} T0"), muted)));
    }

    lines.push(Line::from(Span::styled(
        format!("PROV agent · {}", clock(at_ms)),
        muted,
    )));

    if expanded {
        lines.extend(render_strata(old_lines.len(), history, tokens, plain));
    }
    lines
}

/// Added-line spans with the changed words emphasised. Pairing is by
/// position — the i-th claiming line against the i-th superseded line —
/// which is the pairing a snippet replacement actually made.
fn word_spans(
    old_line: &str,
    new_line: &str,
    normal: Style,
    emphasis: Style,
) -> Vec<Span<'static>> {
    let diff = similar::TextDiff::from_words(old_line, new_line);
    let mut spans = Vec::new();
    for change in diff.iter_all_changes() {
        match change.tag() {
            similar::ChangeTag::Insert => {
                spans.push(Span::styled(change.value().to_string(), emphasis))
            }
            similar::ChangeTag::Equal => {
                spans.push(Span::styled(change.value().to_string(), normal))
            }
            similar::ChangeTag::Delete => {}
        }
    }
    if spans.is_empty() {
        spans.push(Span::raw(new_line.to_string()));
    }
    spans
}

/// Excavation layers: earlier claims on overlapping spans, newest first,
/// each pushed two columns deeper and a step dimmer. At most three
/// layers are dug up; the rest are counted, not hidden.
fn render_strata(
    old_len: usize,
    history: &[PriorEdit],
    tokens: &Tokens,
    plain: bool,
) -> Vec<Line<'static>> {
    let this_span = (1u32, old_len.max(1) as u32);
    let overlapping: Vec<&PriorEdit> = history
        .iter()
        .filter(|prior| prior.span.0 <= this_span.1 && this_span.0 <= prior.span.1)
        .collect();
    if overlapping.is_empty() {
        return Vec::new();
    }
    let muted = ink(plain, tokens.muted, Modifier::empty());
    let mut lines = vec![Line::from(Span::styled("strata:", muted))];
    let shown = overlapping.iter().rev().take(3).collect::<Vec<_>>();
    let depth = shown.len();
    for (depth_index, prior) in shown.iter().enumerate() {
        let indent = " ".repeat(2 + depth_index * 2);
        let style = if plain {
            Style::default().add_modifier(if depth_index == 0 {
                Modifier::empty()
            } else {
                Modifier::DIM
            })
        } else if depth_index == 0 {
            Style::default().fg(tokens.muted)
        } else {
            Style::default()
                .fg(tokens.border)
                .add_modifier(Modifier::DIM)
        };
        lines.push(Line::from(Span::styled(
            format!("{indent}{} layer", clock(prior.at_ms)),
            style,
        )));
        let body_indent = " ".repeat(2 + depth_index * 2 + 2);
        for line in &prior.new_lines {
            lines.push(Line::from(Span::styled(
                format!("{body_indent}{line}"),
                style,
            )));
        }
    }
    let older = overlapping.len().saturating_sub(depth);
    if older > 0 {
        let indent = " ".repeat(2 + depth * 2);
        lines.push(Line::from(Span::styled(
            format!("{indent}⋯ {older} older layers"),
            muted,
        )));
    }
    lines
}

fn render_write(
    path: &str,
    new: &str,
    expanded: bool,
    tokens: &Tokens,
    plain: bool,
) -> Vec<Line<'static>> {
    let header = ink(plain, tokens.text, Modifier::BOLD);
    let muted = ink(plain, tokens.muted, Modifier::empty());
    let body = ink(plain, tokens.text, Modifier::empty());
    let new_lines: Vec<&str> = new.lines().collect();
    let mut lines = vec![Line::from(Span::styled(format!("create {path}"), header))];
    let shown: &[&str] = if expanded || new_lines.len() <= 12 {
        &new_lines
    } else {
        &new_lines[..12]
    };
    for line in shown {
        lines.push(Line::from(Span::styled(format!("+ {line}"), body)));
    }
    if !expanded && new_lines.len() > 12 {
        lines.push(Line::from(Span::styled(
            format!("⋯ {} more lines", new_lines.len() - 12),
            muted,
        )));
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
    fn collapsed_edit_shows_the_redaction_bar_and_span_not_the_ghost() {
        let card = edit_card("let x = 1;\nlet y = 2;", "let x = 9;");
        let lines = render_card(&card, 80, false, 1.0, &[], &tokens(), false);
        let body = text(&lines);
        assert!(body.contains("edit src/a.rs · claim #1 · +1 −2"), "{body}");
        assert!(
            body.contains("SPAN src/a.rs · was 2 lines → now 1 line"),
            "{body}"
        );
        assert!(body.contains("▓▓▓▓▓▓▓▓ (2 lines superseded)"), "{body}");
        assert!(
            !body.contains("let y = 2;"),
            "collapsed hides the ghost: {body}"
        );
        assert!(body.contains("PROV agent · "), "{body}");
    }

    #[test]
    fn expanded_edit_shows_ghost_lines_crossed_out() {
        let card = edit_card("let x = 1;\nlet y = 2;", "let x = 9;");
        let lines = render_card(&card, 80, true, 1.0, &[], &tokens(), false);
        let body = text(&lines);
        assert!(body.contains("- let y = 2;"), "{body}");
        let ghost = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.contains("let y = 2;"))
            .expect("the ghost line renders");
        assert!(
            ghost.style.add_modifier.contains(Modifier::CROSSED_OUT),
            "an expanded ghost is marked as superseded, not deleted: {ghost:?}"
        );
        assert!(
            body.contains("T−1 ────● T0"),
            "fold 1.0 sits at the claim: {body}"
        );
    }

    #[test]
    fn the_changed_word_carries_the_emphasis() {
        let card = edit_card("let timeout = 30;", "let timeout = 60;");
        let lines = render_card(&card, 80, true, 1.0, &[], &tokens(), false);
        let changed = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.contains("60"))
            .expect("the added line renders");
        assert!(
            changed.style.add_modifier.contains(Modifier::BOLD),
            "the changed word is bold: {changed:?}"
        );
        assert_eq!(
            changed.style.fg,
            Some(tokens().accent),
            "and it is the one ember accent, not a second colour: {changed:?}"
        );
    }

    #[test]
    fn fold_zero_solidifies_the_ghost() {
        let card = edit_card("let x = 1;", "let x = 2;");
        let at_claim = render_card(&card, 80, true, 1.0, &[], &tokens(), false);
        let at_fold = render_card(&card, 80, true, 0.0, &[], &tokens(), false);
        let ghost_at = |lines: &[Line<'static>]| {
            lines
                .iter()
                .flat_map(|line| line.spans.iter())
                .find(|span| span.content.contains("let x = 1;"))
                .expect("ghost renders")
                .style
        };
        let claim_style = ghost_at(&at_claim);
        let fold_style = ghost_at(&at_fold);
        assert!(
            claim_style.add_modifier.contains(Modifier::CROSSED_OUT),
            "at the claim the old belief is crossed out"
        );
        assert!(
            !fold_style.add_modifier.contains(Modifier::CROSSED_OUT),
            "scrubbing back solidifies it"
        );
        assert_ne!(claim_style, fold_style);
        assert!(
            text(&at_fold).contains("T−1 ●──── T0"),
            "{}",
            text(&at_fold)
        );
    }

    #[test]
    fn excavation_indents_the_older_layer_deeper() {
        let prior_at = 1_800_000_000_000 - 3_600_000;
        let history = vec![PriorEdit {
            at_ms: prior_at,
            span: (1, 2),
            new_lines: vec!["let x = 1;".to_string(), "let y = 2;".to_string()],
        }];
        let card = edit_card("let x = 9;", "let x = 7;");
        let lines = render_card(&card, 80, true, 1.0, &history, &tokens(), false);
        let body = text(&lines);
        assert!(body.contains("claim #2"), "{body}");
        assert!(body.contains("strata:"), "{body}");
        let header = format!("  {} layer", clock(prior_at));
        assert!(body.contains(&header), "{body}");
        let layer_line = lines
            .iter()
            .find(|line| {
                line.spans
                    .iter()
                    .any(|span| span.content.contains("let y = 2;"))
            })
            .expect("the older layer's line renders");
        let layer_text: String = layer_line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert!(
            layer_text.starts_with("    "),
            "the older layer sits deeper than the claim: {layer_text:?}"
        );
    }

    #[test]
    fn write_card_folds_past_twelve_lines_when_collapsed() {
        let new: String = (0..20).map(|i| format!("line {i}\n")).collect();
        let card = ToolCard::Write {
            path: "src/new.rs".to_string(),
            new,
        };
        let folded = render_card(&card, 80, false, 1.0, &[], &tokens(), false);
        let body = text(&folded);
        assert!(body.contains("create src/new.rs"), "{body}");
        assert!(body.contains("⋯ 8 more lines"), "{body}");
        assert!(!body.contains("line 19"), "{body}");
        let opened = render_card(&card, 80, true, 1.0, &[], &tokens(), false);
        assert!(text(&opened).contains("line 19"));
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
        let changed = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.contains("60"))
            .expect("the added line renders");
        assert_eq!(
            changed.style.fg, None,
            "plain sets no foreground: {changed:?}"
        );
        assert!(
            changed.style.add_modifier.contains(Modifier::BOLD),
            "bold carries the emphasis instead: {changed:?}"
        );
        for line in &lines {
            for span in &line.spans {
                assert_eq!(
                    span.style.fg, None,
                    "plain sets no colour anywhere: {span:?}"
                );
            }
        }
        assert!(text(&lines).contains("superseded") || text(&lines).contains("SPAN"));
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
