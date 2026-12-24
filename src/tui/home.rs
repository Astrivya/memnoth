//! The brief — the home screen — and its answer to the window it was given.
//!
//! The screen reads in one pass: the masthead says what this is and whether
//! anything needs a person; the identity line says which conversation is open;
//! `status` lists the workspace facts with the health glyph attached to the
//! value it describes; `team` offers the account's team actions under them;
//! `suggested` numbers the ways to act. On a tall window the facts and the team
//! rows stay at the top and `suggested` is anchored just above the prompt, so the
//! whitespace falls between the blocks instead of stranding the actions in
//! the middle of an empty frame.
//!
//! Two rules hold in every layout:
//!
//! * **A value wraps; it is never cut at the frame edge.** The old brief
//!   ellipsized `graph  765 files · 12,624 symbols · 0 stal…` at 80 columns,
//!   throwing away the number the row existed to report.
//! * **`suggested` never loses its last action.** Height trims a whole action
//!   before it drops facts, and drops whole facts before it halves one: an
//!   action is the reason the screen exists.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::output::ellipsize;
use crate::tui::app::{Fact, Home, HomeState, Step, TeamUpdate, wrap_text};
use crate::tui::theme::{Tokens, tokens};

/// Width of the label column in the brief's facts.
const FACT_LABEL: usize = 12;

/// Width of the health glyph and the space after it, before a fact's value.
/// Reserved on every row, glyph or not, so all values start in one column.
const FACT_GLYPH: usize = 2;

/// Width of the command column in `suggested` when the description sits beside it.
const STEP_COLUMN: usize = 16;

/// The `▸ ` selection marker and the `[1]` quick-pick chip before a command.
const STEP_PREFIX: usize = 6;

/// Keep labels and values on the same row down to a genuinely narrow window.
/// Values wrap beside their label above this threshold; stacking is reserved
/// for widths where the label and a useful value fragment cannot share a row.
const COMPACT_MIN_WIDTH: u16 = 48;

/// A wide window at or below this height is a strip: the facts on one line and
/// the actions under them, with nothing that needs a paragraph.
const STRIP_MAX_HEIGHT: u16 = 17;

/// How the brief answers the window it was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HomeLayout {
    /// One column, inline label and value, the description beside the command.
    Compact,
    /// One column, the fact label on its own line above the value.
    Portrait,
    /// Wide but short: a status line and the actions.
    Strip,
}

impl HomeLayout {
    fn for_size(width: u16, height: u16) -> Self {
        if width >= COMPACT_MIN_WIDTH && height <= STRIP_MAX_HEIGHT {
            Self::Strip
        } else if width < COMPACT_MIN_WIDTH {
            Self::Portrait
        } else {
            Self::Compact
        }
    }
}

/// Draw the brief inside `area`.
///
/// `plain` is the caller's screen-reader mode (ui.rs owns that spelling):
/// in plain mode the decorative section rules are suppressed, because a
/// rule of `─` reads as nothing but noise to a text lineariser.
pub(crate) fn draw(frame: &mut Frame, area: Rect, home: &Home, cursor: usize, plain: bool) {
    // Two columns of left inset, no border and no title: the screen already is
    // the home, and a box drawn around it costs two rows to say so.
    let inner = Rect {
        x: area.x + 2.min(area.width),
        y: area.y,
        width: area.width.saturating_sub(2),
        height: area.height,
    };
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    match HomeLayout::for_size(inner.width, inner.height) {
        HomeLayout::Strip => strip(frame, inner, home, cursor, plain),
        HomeLayout::Compact => column(frame, inner, home, cursor, false, plain),
        HomeLayout::Portrait => column(frame, inner, home, cursor, true, plain),
    }
}

// ── one column: compact and portrait ──────────────────────────────────────

fn column(frame: &mut Frame, area: Rect, home: &Home, cursor: usize, stacked: bool, plain: bool) {
    let width = area.width as usize;
    let height = area.height as usize;

    let mut top = vec![masthead(home, width)];
    if let Some(tagline) = tagline(width) {
        top.push(tagline);
    }
    top.extend(identity_rows(home, width));
    top.push(Line::from(""));
    top.push(section_heading("status", width, plain));

    let groups = if stacked {
        stacked_groups(&home.facts, width)
    } else {
        inline_groups(&home.facts, width)
    };
    let team_base = home.team_actions();
    let mut team = update_groups(&home.team, width, cursor);
    let mut actions = step_groups(
        &home.steps,
        width,
        // Team rows hold the cursor positions before `suggested`; a cursor in
        // that range selects no step.
        cursor.checked_sub(team_base).unwrap_or(usize::MAX),
        home.invitation.as_deref(),
    );

    // The team block is news where `suggested` is the next step, so the news
    // gives way first — one whole row at a time — and only then does
    // `suggested` lose its last action. Facts are never halved; a row is.
    loop {
        let first_fact = groups.first().map(Vec::len).unwrap_or(0);
        let cost = top.len()
            + first_fact
            + section_rows(&team)
            + section_rows(&actions)
            + separator_rows(&team, &actions, !groups.is_empty());
        if cost <= height {
            break;
        }
        if !team.is_empty() {
            team.pop();
        } else if actions.len() > 1 {
            actions.pop();
        } else {
            break;
        }
    }

    // One blank row between each pair of sections that is drawn. Reserving it
    // here keeps that gap from closing to zero when facts fill their room.
    let reserved = top.len()
        + section_rows(&team)
        + section_rows(&actions)
        + separator_rows(&team, &actions, !groups.is_empty());
    let room = height.saturating_sub(reserved);
    let facts = fit_groups(groups, room);
    let has_facts = !facts.is_empty();

    let mut lines = top;
    lines.extend(facts);
    if !team.is_empty() {
        if has_facts {
            lines.push(Line::from(""));
        }
        lines.push(section_heading("team", width, plain));
        for group in team {
            lines.extend(group);
        }
    }
    if !actions.is_empty() {
        let bottom_rows: usize = 1 + actions.iter().map(Vec::len).sum::<usize>();
        // The blank rows are the breathing space between what is here and what
        // to do, and they sit above `suggested` so the numbered rows end flush with
        // the prompt that runs them.
        let gap = height.saturating_sub(lines.len() + bottom_rows);
        for _ in 0..gap {
            lines.push(Line::from(""));
        }
        lines.push(section_heading("suggested", width, plain));
        for group in actions {
            lines.extend(group);
        }
    }
    finish(frame, area, lines, height);
}

// ── two columns ──────────────────────────────────────────────────────────

fn strip(frame: &mut Frame, area: Rect, home: &Home, cursor: usize, plain: bool) {
    let width = area.width as usize;
    let height = area.height as usize;
    let mut lines = vec![masthead(home, width)];
    if let Some(tagline) = tagline(width) {
        lines.push(tagline);
    }
    lines.extend(identity_rows(home, width));
    lines.push(status_row(home, width));

    // The strip carries the same two sections as the column, in the same
    // order, with a whole row dropped when the height runs out.
    let sections = [
        ("team", update_groups(&home.team, width, cursor)),
        (
            "suggested",
            step_groups(
                &home.steps,
                width,
                cursor
                    .checked_sub(home.team_actions())
                    .unwrap_or(usize::MAX),
                home.invitation.as_deref(),
            ),
        ),
    ];
    for (label, groups) in sections {
        if groups.is_empty() {
            continue;
        }
        // Two actions, inline: the strip exists for the person who already
        // knows the workspace and wants the next step without a wall of text.
        let mut used = lines.len() + 2; // the blank row and the heading
        lines.push(Line::from(""));
        lines.push(section_heading(label, width, plain));
        for group in groups {
            if used + group.len() > height {
                break;
            }
            used += group.len();
            lines.extend(group);
        }
    }
    finish(frame, area, lines, height);
}

/// One row: the workspace, then the facts whose state needs a person.
///
/// Whole facts come and go; a value is ellipsized only when it is the one
/// fact kept and still does not fit alone. The old per-fact share cut every
/// value to a quarter of the row, so at 80 columns each fact arrived at the
/// frame already halved — whole-fact dropping keeps the facts that remain
/// readable to their last character.
fn status_row(home: &Home, width: usize) -> Line<'static> {
    let t = tokens();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for label in ["workspace", "graph", "vault"] {
        let Some(fact) = home.facts.iter().find(|fact| fact.label == label) else {
            continue;
        };
        let badge_text = badge(fact)
            .map(|(mark, _)| format!("{mark} "))
            .unwrap_or_default();
        let segment =
            label.chars().count() + 1 + badge_text.chars().count() + fact.value.chars().count();
        let separator = if spans.is_empty() { 0 } else { 3 };
        if !spans.is_empty() && used + separator + segment > width {
            break;
        }
        if !spans.is_empty() {
            spans.push(Span::styled(" · ", Style::default().fg(t.muted)));
            used += separator;
        }
        spans.push(Span::styled(
            format!("{label} "),
            Style::default().fg(t.muted),
        ));
        if let Some((mark, style)) = badge(fact) {
            spans.push(Span::styled(format!("{mark} "), style));
        }
        // The first kept fact is ellipsized only if it alone overflows.
        let room =
            width.saturating_sub(used + label.chars().count() + 1 + badge_text.chars().count());
        spans.push(Span::styled(
            ellipsize(&fact.value, room.max(1)),
            value_style(fact),
        ));
        used += label.chars().count() + 1 + badge_text.chars().count() + fact.value.chars().count();
    }
    Line::from(spans)
}

// ── the pieces ───────────────────────────────────────────────────────────

/// The wordmark, the release, and the one number worth seeing before reading
/// anything else: how many facts need a person.
///
/// A healthy screen says nothing at all; a screen with work says `! 2 need
/// attention`. The glyph and the words both carry it, so `NO_COLOR` loses the
/// emphasis but not the meaning.
fn masthead(home: &Home, width: usize) -> Line<'static> {
    let t = tokens();
    let mut spans = vec![
        Span::styled(
            "memnoth",
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" v{}", env!("CARGO_PKG_VERSION")),
            Style::default().fg(t.muted),
        ),
        Span::styled(" beta", Style::default().fg(t.muted)),
    ];
    if let Some(latest) = &home.update_available {
        spans.push(Span::styled(
            format!(" → v{latest}"),
            Style::default().fg(t.accent),
        ));
        spans.push(Span::styled("  /update", Style::default().fg(t.muted)));
    }
    let used: usize = spans.iter().map(|span| span.content.chars().count()).sum();
    // Attention outranks history. When nothing needs a person, the number of
    // turns behind `esc` is the one fact worth the right edge — history belongs
    // with the identity, not in the key bar at the bottom.
    let right = attention_summary(home).or_else(|| {
        (home.hidden_turns > 0).then(|| {
            (
                format!(
                    "{} turn{}",
                    home.hidden_turns,
                    if home.hidden_turns == 1 { "" } else { "s" }
                ),
                Style::default().fg(t.muted),
            )
        })
    });
    if let Some((summary, style)) = right {
        let gap = width.saturating_sub(used + summary.chars().count());
        if gap >= 2 {
            spans.push(Span::raw(" ".repeat(gap)));
            spans.push(Span::styled(summary, style));
        }
    }
    Line::from(spans)
}

fn attention_summary(home: &Home) -> Option<(String, Style)> {
    let t = tokens();
    let attention = home
        .facts
        .iter()
        .filter(|fact| visible_fact(fact))
        .filter(|fact| matches!(fact.state, HomeState::Missing | HomeState::Stale))
        .count();
    // Silence is the healthy state. A right-aligned `● ready` spends the most
    // valuable row on saying nothing is wrong, every launch, forever.
    if attention == 0 {
        return None;
    }
    // The count alone was dead noise — a warning with no door. Name the
    // first fix instead: the suggested steps below carry one runnable step
    // per missing fact, numbered, and Enter (or its number) runs the
    // highlighted one. The masthead points at that step by its command.
    let fix = home
        .steps
        .iter()
        .find(|step| {
            step.runnable
                && matches!(
                    step.command.as_str(),
                    "/vault init" | "/kg index" | "/model" | "/doctor"
                )
        })
        .map(|step| step.command.clone());
    let text = match (attention, fix) {
        (1, Some(fix)) => format!("! 1 needs attention · {fix}"),
        (1, None) => "! 1 needs attention".to_string(),
        (n, Some(fix)) => format!("! {n} need attention · enter runs {fix}"),
        (n, None) => format!("! {n} need attention"),
    };
    Some((text, Style::default().fg(t.warning)))
}

/// The identity is a caption, so it may be cut at the frame edge — but the
/// session name comes first, because that is the fact the line exists for.
fn identity_rows(home: &Home, width: usize) -> Vec<Line<'static>> {
    // The default conversation on a local machine has nothing to say here:
    // `session "main" · local` only restates the screen. A row that is present
    // but empty would still cost the line.
    if home.identity.trim().is_empty() {
        return Vec::new();
    }
    let t = tokens();
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (index, segment) in home.identity.split(" · ").enumerate() {
        if index > 0 {
            spans.push(Span::styled(" · ", Style::default().fg(t.muted)));
        }
        let style = if segment.starts_with("session ") {
            Style::default().fg(t.text)
        } else {
            Style::default().fg(t.muted)
        };
        spans.push(Span::styled(segment.to_string(), style));
    }
    let used: usize = spans.iter().map(|span| span.content.chars().count()).sum();
    let captioned = if used <= width {
        Line::from(spans)
    } else {
        // Its full form is one `/whoami` away; the facts below are not.
        Line::from(Span::styled(
            ellipsize(&home.identity, width),
            Style::default().fg(t.muted),
        ))
    };
    // The turn count is a key hint, not a fact: it lives in the footer beside
    // `esc`, where the key it describes already is. A second row for it only
    // gave the caption something to say.
    vec![captioned]
}

/// The one line of promise under the wordmark.
///
/// The home is the product's face: it opens every launch, and it is the only
/// surface that says what this thing is. One muted row is identity, not chrome.
/// Narrow windows keep the wordmark and drop the sentence — the brand survives,
/// the promise does not push a fact off the screen.
const TAGLINE: &str = "memory for your code";

/// The narrowest window that can hold the tagline without wrapping it.
const TAGLINE_MIN_WIDTH: usize = 60;

fn tagline(width: usize) -> Option<Line<'static>> {
    if width < TAGLINE_MIN_WIDTH {
        return None;
    }
    Some(Line::from(Span::styled(
        TAGLINE,
        Style::default().fg(tokens().muted),
    )))
}

/// A named section: the label, then a rule to the edge. One row of structure
/// instead of the old bare lowercase word, and no box to pay for it.
fn section_heading(label: &str, width: usize, plain: bool) -> Line<'static> {
    let t = tokens();
    let used = label.chars().count() + 1;
    let rule = if plain { 0 } else { width.saturating_sub(used) };
    let mut spans = vec![Span::styled(
        label.to_string(),
        Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
    )];
    if rule > 0 {
        spans.push(Span::styled(
            format!(" {}", "─".repeat(rule)),
            Style::default().fg(t.border),
        ));
    }
    Line::from(spans)
}

fn value_style(fact: &Fact) -> Style {
    let t = tokens();
    match fact.state {
        HomeState::Ready | HomeState::Empty | HomeState::Working => Style::default().fg(t.text),
        HomeState::Missing | HomeState::Stale => Style::default().fg(t.warning),
    }
}

/// The glyph a fact's health earns, when health is what the row is about.
///
/// `workspace` is a fact, not a state: a green dot beside a path would
/// congratulate the person for a directory. The glyph carries the meaning;
/// colour only emphasises it, so `NO_COLOR` loses nothing a reader needs.
fn badge(fact: &Fact) -> Option<(char, Style)> {
    let t = tokens();
    if !matches!(fact.label, "graph" | "vault" | "model") {
        return None;
    }
    let (mark, colour) = match fact.state {
        HomeState::Ready => ('●', t.success),
        HomeState::Stale => ('!', t.warning),
        HomeState::Missing => ('○', t.warning),
        // A vault with no beliefs is present but idle. Green would say it is
        // healthy; yellow would say it is broken. It is neither.
        HomeState::Empty => ('–', t.muted),
        // The live stage carries a spinner in its value; a second glyph here
        // would give one row two statuses.
        HomeState::Working => return None,
    };
    Some((mark, Style::default().fg(colour)))
}

/// Facts as groups, so a short window drops a whole fact instead of half of one.
fn inline_groups(facts: &[Fact], width: usize) -> Vec<Vec<Line<'static>>> {
    facts
        .iter()
        .filter(|fact| visible_fact(fact))
        .map(|fact| inline_fact(fact, width))
        .collect()
}

fn stacked_groups(facts: &[Fact], width: usize) -> Vec<Vec<Line<'static>>> {
    facts
        .iter()
        .filter(|fact| visible_fact(fact))
        .map(|fact| stacked_fact(fact, width))
        .collect()
}

/// Rows one action section costs, its heading included.
fn section_rows(groups: &[Vec<Line<'static>>]) -> usize {
    if groups.is_empty() {
        0
    } else {
        1 + groups.iter().map(Vec::len).sum::<usize>()
    }
}

/// The blank rows between `status`, `team` and `suggested` when all are drawn.
fn separator_rows(
    team: &[Vec<Line<'static>>],
    suggested: &[Vec<Line<'static>>],
    facts: bool,
) -> usize {
    usize::from(!team.is_empty() && facts)
        + usize::from(!suggested.is_empty() && (!team.is_empty() || facts))
}

/// The team section: one row per update, newest first.
///
/// Only rows that open something take a cursor position, so the marker and the
/// arrow keys skip a sentence the way the step list skips an invitation.
fn update_groups(updates: &[TeamUpdate], width: usize, cursor: usize) -> Vec<Vec<Line<'static>>> {
    let mut position = 0usize;
    updates
        .iter()
        .map(|update| {
            let selectable = update.command.is_some();
            let selected = selectable && cursor == position;
            if selectable {
                position += 1;
            }
            vec![update_row(update, width, selected)]
        })
        .collect()
}

/// When it happened, who, and what — or, when there is nothing to report, the
/// command that opens the view that would say.
///
/// The age and the actor are columns, so three rows read as one timeline
/// rather than three unrelated sentences. The text is ellipsised, never
/// wrapped: an update that takes two rows turns the feed into prose. An
/// unread message is marked with `●`, which survives NO_COLOR; the selected
/// row carries `▸` and the accent, the two cues that survive it too.
fn update_row(update: &TeamUpdate, width: usize, selected: bool) -> Line<'static> {
    const AGE: usize = 8;
    const ACTOR: usize = 12;
    const COMMAND: usize = 16;
    let t = tokens();
    let marker = if selected {
        Span::styled(
            "▸ ",
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
        )
    } else if update.unread {
        Span::styled("● ", Style::default().fg(t.accent))
    } else {
        Span::raw("  ")
    };
    if update.command.is_none() {
        return Line::from(vec![
            marker,
            Span::styled(
                ellipsize(&update.text, width.saturating_sub(2)),
                Style::default().fg(t.muted),
            ),
        ]);
    }
    if update.age.is_empty() {
        // An action row: the command that opens the view, and why it is worth
        // a key. It is an empty state, so there is no event to date.
        let command = update.command.clone().unwrap_or_default();
        let head = format!("{:<COMMAND$}", ellipsize(&command, COMMAND));
        let room = width.saturating_sub(2 + COMMAND + 1);
        let head_style = if selected {
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(t.text)
        };
        let mut spans = vec![marker, Span::styled(head, head_style)];
        if update.text.chars().count() <= room {
            spans.push(Span::styled(
                format!(" {}", update.text),
                Style::default().fg(t.muted),
            ));
        }
        return Line::from(spans);
    }
    let age = format!("{:<AGE$}", ellipsize(&update.age, AGE));
    let actor = format!("{:<ACTOR$}", ellipsize(&update.actor, ACTOR));
    let used = 2 + AGE + 2 + ACTOR + 2;
    let text = ellipsize(&update.text, width.saturating_sub(used).max(8));
    let actor_style = if selected || update.unread {
        Style::default().fg(t.accent)
    } else {
        Style::default().fg(t.muted)
    };
    let text_style = if selected {
        Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.text)
    };
    Line::from(vec![
        marker,
        Span::styled(age, Style::default().fg(t.muted)),
        Span::raw("  "),
        Span::styled(actor, actor_style),
        Span::raw("  "),
        Span::styled(text, text_style),
    ])
}

fn visible_fact(fact: &Fact) -> bool {
    matches!(fact.label, "workspace" | "vault" | "graph")
}

fn inline_fact(fact: &Fact, width: usize) -> Vec<Line<'static>> {
    let t = tokens();
    let room = width.saturating_sub(FACT_LABEL + FACT_GLYPH).max(8);
    let mut rows = Vec::new();
    for (index, chunk) in wrap_text(&fact.value, room).iter().enumerate() {
        let mut spans = Vec::new();
        if index == 0 {
            spans.push(Span::styled(
                format!("{:<FACT_LABEL$}", fact.label),
                Style::default().fg(t.muted),
            ));
        } else {
            spans.push(Span::raw(" ".repeat(FACT_LABEL)));
        }
        match (index, badge(fact)) {
            (0, Some((mark, style))) => spans.push(Span::styled(format!("{mark} "), style)),
            (0, None) | (_, Some(_)) => spans.push(Span::raw(" ".repeat(FACT_GLYPH))),
            (_, None) => {}
        }
        spans.push(Span::styled(chunk.clone(), value_style(fact)));
        rows.push(Line::from(spans));
    }
    rows
}

fn stacked_fact(fact: &Fact, width: usize) -> Vec<Line<'static>> {
    let t = tokens();
    let glyph = badge(fact);
    let room = width.saturating_sub(4).max(8);
    let mut rows = vec![Line::from(Span::styled(
        fact.label.to_string(),
        Style::default().fg(t.muted),
    ))];
    for (index, chunk) in wrap_text(&fact.value, room).iter().enumerate() {
        let mut spans = vec![Span::raw("  ")];
        match (index, glyph) {
            (0, Some((mark, style))) => spans.push(Span::styled(format!("{mark} "), style)),
            (_, Some(_)) => spans.push(Span::raw("  ")),
            _ => {}
        }
        spans.push(Span::styled(chunk.clone(), value_style(fact)));
        rows.push(Line::from(spans));
    }
    rows
}

/// Ink for the selected action on the brief.
///
/// The theme's `selection()` paints a whole bright band, which is right for a
/// list where an entire row must read as one block. On the brief a single
/// action with an orange block behind it is a glare, so selection is carried
/// by the ink instead: the marker, the number and the command take the accent
/// in bold, the detail stays muted, and there is deliberately **no background
/// fill**. The literal `▸` marker and the bold weight both survive
/// `strip_colors`, so the cue holds under `Palette::NoColor`.
struct StepStyle {
    marker: Style,
    number: Style,
    command: Style,
    detail: Style,
}

fn step_styles(t: Tokens) -> StepStyle {
    StepStyle {
        // A contrasting ink token plus BOLD, never `selected_bg` as a fill.
        marker: Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
        number: Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
        command: Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
        detail: Style::default().fg(t.muted),
    }
}

/// `suggested`, one row per action: the key that runs it, the command, and — when
/// the window can spare the room — the clause that says why.
///
/// Nothing here wraps. A hint that falls to a second line doubles the height
/// of the block and turns a numbered list of verbs into prose; the hint is
/// optional, so a narrow window drops it instead of indenting it.
///
/// The `[1]` chip is not decoration: the footer promises `1–3 choose`, and a
/// promise the rows do not name is a riddle. The chip is the number key, in
/// the order `home_jump` reads it.
fn step_groups(
    steps: &[Step],
    width: usize,
    cursor: usize,
    invitation: Option<&str>,
) -> Vec<Vec<Line<'static>>> {
    let t = tokens();
    // The command column is worth its width only when a few words of hint fit
    // beside it; below that the commands stand on their own.
    let aligned = width >= STEP_PREFIX + STEP_COLUMN + 8;
    let chosen = step_styles(t);
    let mut groups = Vec::new();

    for (index, step) in steps.iter().enumerate() {
        let selected = index == cursor && step.runnable;
        let (marker_style, number_style, command_style, detail_style) = if selected {
            (chosen.marker, chosen.number, chosen.command, chosen.detail)
        } else {
            (
                Style::default().fg(t.muted),
                Style::default().fg(t.muted),
                Style::default().fg(t.text),
                Style::default().fg(t.muted),
            )
        };
        // Selection changes ink, not fill: the `▸` marker, the accented number
        // and the bold command name the row Enter runs. No span here paints a
        // background block behind the text.
        let marker = if selected { "▸ " } else { "  " };
        // A row that cannot run gets no number, because a key that does
        // nothing is worse than no key at all.
        let chip = if step.runnable {
            format!("{:<4}", format!("[{}]", index + 1))
        } else {
            "    ".to_string()
        };

        // One row per action, never two. The command is padded into a column
        // when the window can afford it, and the hint shares that row only if
        // it fits whole: a hint that would wrap is dropped, because a second
        // line under a verb reads as prose and doubles the block.
        let mut head = if aligned {
            format!("{:<width$}", step.command, width = STEP_COLUMN)
        } else {
            step.command.clone()
        };
        let room = width.saturating_sub(STEP_PREFIX + head.chars().count() + 1);
        let mut spans = vec![
            Span::styled(marker, marker_style),
            Span::styled(chip, number_style),
        ];
        if !step.description.is_empty() && step.description.chars().count() <= room {
            head.push(' ');
            spans.push(Span::styled(head, command_style));
            spans.push(Span::styled(step.description.clone(), detail_style));
        } else {
            spans.push(Span::styled(head, command_style));
        }
        groups.push(vec![Line::from(spans)]);
    }

    // The row that is not a verb: it says what the prompt accepts, and the
    // cursor skips it, so nothing looks clickable and does nothing.
    if let Some(invitation) = invitation {
        let muted = Style::default().fg(t.muted);
        let head = if aligned {
            format!("{:<width$}", "ask anything", width = STEP_COLUMN)
        } else {
            "ask anything".to_string()
        };
        let room = width.saturating_sub(STEP_PREFIX + head.chars().count() + 1);
        // The invitation is the whole row. Without room for its clause it is
        // not a row at all: `ask anything` alone names nothing.
        if invitation.chars().count() <= room {
            groups.push(vec![Line::from(vec![
                Span::raw(" ".repeat(STEP_PREFIX)),
                Span::styled(format!("{head} "), muted),
                Span::styled(invitation.to_string(), muted),
            ])]);
        }
    }

    groups
}

/// Keep whole facts while they fit, and always keep at least one: a brief with
/// no facts is a header, and a half-drawn fact is worse than an absent one.
fn fit_groups(groups: Vec<Vec<Line<'static>>>, room: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let mut used = 0;
    for group in groups {
        if used + group.len() > room && !out.is_empty() {
            break;
        }
        used += group.len();
        out.extend(group);
    }
    out
}

fn finish(frame: &mut Frame, area: Rect, mut lines: Vec<Line<'static>>, height: usize) {
    lines.truncate(height);
    while lines.len() < height {
        lines.push(Line::from(""));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
mod tests;
