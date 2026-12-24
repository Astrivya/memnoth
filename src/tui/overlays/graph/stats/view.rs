// ── Drawing helpers ───────────────────────────────────────────────────────

fn panel(title: &str, t: Tokens, color: Color) -> Block<'static> {
    Block::default()
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(color).add_modifier(BOLD),
        ))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(blend(t.border, color, 40)))
        .style(Style::default().bg(card_ground(t)))
}
fn kpi(frame: &mut Frame, area: Rect, t: Tokens, value: u64, label: &str, sub: &str, color: Color) {
    kpi_value(frame, area, t, &compact(value), label, sub, color);
}
#[allow(clippy::too_many_arguments)]
fn kpi_value(
    frame: &mut Frame,
    area: Rect,
    t: Tokens,
    value: &str,
    label: &str,
    sub: &str,
    color: Color,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(blend(t.border, color, 40)))
        .style(Style::default().bg(card_ground(t)));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let lines = vec![
        Line::from(vec![
            Span::styled(
                format!(" {value}  "),
                Style::default().fg(color).add_modifier(BOLD),
            ),
            Span::styled(label.to_string(), Style::default().fg(t.muted)),
        ]),
        Line::from(Span::styled(
            format!(" {sub}"),
            Style::default().fg(t.muted),
        )),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
}
fn field(label: &str, value: &str, t: Tokens) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("  {label:<11}"), Style::default().fg(t.muted)),
        Span::styled(value.to_string(), Style::default().fg(t.text)),
    ])
}
fn meter(label: &str, value: u64, width: u16, color: Color, t: Tokens) -> Line<'static> {
    let bar_width = width.saturating_sub(28).max(4) as usize;
    Line::from(vec![
        Span::styled(format!("  {label:<11}"), Style::default().fg(t.muted)),
        bar(value, bar_width, color),
        Span::styled(
            format!(" {:>8}", compact(value)),
            Style::default().fg(t.text),
        ),
    ])
}
fn day_field(label: &str, value: String, t: Tokens) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("  {label:<13}"), Style::default().fg(t.muted)),
        Span::styled(value, Style::default().fg(t.text)),
    ])
}
fn empty_state(frame: &mut Frame, area: Rect, t: Tokens, glyph: &str, title: &str, hint: &str) {
    let lines = vec![
        Line::raw(""),
        Line::from(Span::styled(
            format!("   {glyph}"),
            Style::default().fg(t.accent).add_modifier(BOLD),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            format!("  {title}"),
            Style::default().fg(t.text).add_modifier(BOLD),
        )),
        Line::from(Span::styled(
            format!("  {hint}"),
            Style::default().fg(t.muted),
        )),
    ];
    frame.render_widget(Paragraph::new(lines), area);
}
/// Five glyph rows of block numerals. A compact suffix keeps a large count in
/// one hero line instead of wrapping the poster.
fn big_count(value: u64) -> Vec<String> {
    const HEIGHT: usize = 5;
    let text = if value >= 1_000_000_000 {
        format!("{:.1}B", value as f64 / 1_000_000_000.0)
    } else if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    } else if value >= 10_000 {
        format!("{:.1}K", value as f64 / 1_000.0)
    } else {
        value.to_string()
    };
    let mut rows = vec![String::new(); HEIGHT];
    for (index, ch) in text.chars().enumerate() {
        let glyph = glyph_for(ch);
        for (row, part) in rows.iter_mut().zip(glyph) {
            if index > 0 {
                row.push(' ');
            }
            row.push_str(part);
        }
    }
    rows
}
fn glyph_for(ch: char) -> [&'static str; 5] {
    match ch {
        '0' => ["███", "█ █", "█ █", "█ █", "███"],
        '1' => [" █ ", "██ ", " █ ", " █ ", "███"],
        '2' => ["███", "  █", "███", "█  ", "███"],
        '3' => ["███", "  █", "███", "  █", "███"],
        '4' => ["█ █", "█ █", "███", "  █", "  █"],
        '5' => ["███", "█  ", "███", "  █", "███"],
        '6' => ["███", "█  ", "███", "█ █", "███"],
        '7' => ["███", "  █", "  █", "  █", "  █"],
        '8' => ["███", "█ █", "███", "█ █", "███"],
        '9' => ["███", "█ █", "███", "  █", "███"],
        '.' => ["   ", "   ", "   ", "   ", " █ "],
        'K' => ["█ █", "██ ", "█ █", "█ █", "█ █"],
        'M' => ["█ █", "███", "█ █", "█ █", "█ █"],
        'B' => ["██ ", "█ █", "██ ", "█ █", "██ "],
        _ => ["   ", "   ", "   ", "   ", "   "],
    }
}
fn spaced(label: &str) -> String {
    let mut out = String::with_capacity(label.len() * 2);
    for (index, ch) in label.chars().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}
/// A GitHub-style calendar: weeks are columns, Monday is the top row.
fn heatmap_lines(
    t: Tokens,
    history: &stats::HistoryStats,
    today: i64,
    weeks: usize,
    select: Option<i64>,
    cell_width: usize,
) -> Vec<Line<'static>> {
    let weeks = weeks.max(1);
    let mut start = today - (weeks as i64 * 7 - 1);
    start -= stats::weekday_index(stats::date_for_day(start)) as i64;
    let cols = (((today - start) / 7) + 1).max(1) as usize;

    let max = history
        .days
        .iter()
        .filter(|day| day.day >= start && day.day <= today)
        .map(DayActivity::weight)
        .max()
        .unwrap_or(0);

    // Month names sit over the first column of each month.
    let mut month_cells = vec![' '; cols * cell_width];
    let mut last_month = 0u32;
    let mut label_end = 0usize;
    for col in 0..cols {
        let monday = stats::date_for_day(start + col as i64 * 7);
        if monday.month() == last_month {
            continue;
        }
        last_month = monday.month();
        let abbrev = stats::month_abbr(monday.month());
        let x = col * cell_width;
        if x > 0 && x < label_end + 2 {
            continue;
        }
        for (offset, ch) in abbrev.chars().enumerate() {
            if let Some(cell) = month_cells.get_mut(x + offset) {
                *cell = ch;
            }
        }
        label_end = x + abbrev.chars().count();
    }
    let mut lines = vec![Line::from(Span::styled(
        format!("  {}", month_cells.into_iter().collect::<String>()),
        Style::default().fg(t.muted),
    ))];

    for (row, label) in WEEKDAYS.iter().enumerate() {
        let mut spans = vec![Span::styled(
            format!("{label} "),
            Style::default().fg(t.muted),
        )];
        for col in 0..cols {
            let day = start + col as i64 * 7 + row as i64;
            let span = if day > today {
                Span::styled(" ".repeat(cell_width), Style::default())
            } else {
                let value = history.day(day).map(DayActivity::weight).unwrap_or(0);
                let level = heat_level(value, max);
                if select == Some(day) {
                    Span::styled(
                        heat_glyph(cell_width, level.max(1)),
                        Style::default()
                            .fg(ground(t))
                            .bg(t.accent)
                            .add_modifier(BOLD),
                    )
                } else if value == 0 {
                    Span::styled(
                        heat_glyph(cell_width, 0),
                        Style::default().fg(blend(ground(t), t.border, 55)),
                    )
                } else {
                    Span::styled(
                        heat_glyph(cell_width, level),
                        Style::default().fg(heat_color(t, level)),
                    )
                }
            };
            spans.push(span);
        }
        lines.push(Line::from(spans));
    }
    lines
}
fn legend_line(t: Tokens, cell_width: usize) -> Line<'static> {
    let mut spans = vec![Span::styled("  less ", Style::default().fg(t.muted))];
    for level in 1..=4 {
        spans.push(Span::styled(
            heat_glyph(cell_width, level),
            Style::default().fg(heat_color(t, level)),
        ));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled("more", Style::default().fg(t.muted)));
    Line::from(spans)
}
fn heat_level(value: u64, max: u64) -> u8 {
    if value == 0 || max == 0 {
        return 0;
    }
    ((value.saturating_mul(4)).div_ceil(max)).clamp(1, 4) as u8
}
fn heat_glyph(cell_width: usize, level: u8) -> String {
    let level = level.min(4) as usize;
    if cell_width >= 2 {
        if level == 0 {
            "··".to_string()
        } else {
            "██".to_string()
        }
    } else {
        ["·", "░", "▒", "▓", "█"][level].to_string()
    }
}
fn heat_color(t: Tokens, level: u8) -> Color {
    let base = ground(t);
    match level {
        0 => blend(base, t.border, 55),
        1 => blend(base, t.accent, 28),
        2 => blend(base, t.accent, 48),
        3 => blend(base, t.accent, 72),
        _ => t.accent,
    }
}
fn sparkline(values: &[u64], color: Color) -> Span<'static> {
    const GLYPHS: [&str; 8] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇"];
    let max = values.iter().copied().max().unwrap_or(0).max(1);
    let text: String = values
        .iter()
        .map(|value| GLYPHS[((*value * 7) / max) as usize])
        .collect();
    Span::styled(text, Style::default().fg(color))
}
fn bar(value: u64, width: usize, color: Color) -> Span<'static> {
    let filled = value.min(width as u64) as usize;
    Span::styled(
        format!("{}{}", "▰".repeat(filled), "▱".repeat(width - filled)),
        Style::default().fg(color),
    )
}
/// The page ground. A dark palette gets true black, not a tinted wash; a light
/// palette keeps its own canvas so its dark text stays readable.
fn ground(t: Tokens) -> Color {
    match t.canvas {
        Color::Rgb(r, g, b) if (r as u16 + g as u16 + b as u16) < 384 => Color::Rgb(0, 0, 0),
        _ => t.canvas,
    }
}
fn card_ground(t: Tokens) -> Color {
    match t.canvas {
        Color::Rgb(r, g, b) if (r as u16 + g as u16 + b as u16) < 384 => Color::Rgb(0, 0, 0),
        _ => t.surface,
    }
}
/// Mix `tint` into `base`. Non-RGB colours pass through unchanged, so every
/// palette keeps working even if a terminal reports an indexed colour.
fn blend(base: Color, tint: Color, percent: u8) -> Color {
    let (Color::Rgb(br, bg, bb), Color::Rgb(tr, tg, tb)) = (base, tint) else {
        return base;
    };
    let p = percent.min(100) as u32;
    let mix = |b: u8, t: u8| ((b as u32 * (100 - p) + t as u32 * p) / 100) as u8;
    Color::Rgb(mix(br, tr), mix(bg, tg), mix(bb, tb))
}
fn range_label(today: i64) -> String {
    let first = today - (stats::HEATMAP_DAYS as i64 - 1);
    let a = stats::date_for_day(first);
    let b = stats::date_for_day(today);
    if a.year() == b.year() {
        format!(
            "{} – {} {}",
            stats::month_abbr(a.month()),
            stats::month_abbr(b.month()),
            b.year()
        )
    } else {
        format!(
            "{} {} – {} {}",
            stats::month_abbr(a.month()),
            a.year(),
            stats::month_abbr(b.month()),
            b.year()
        )
    }
}
/// No calls is not a 100% success rate; it is an absence of evidence.
fn success_label(calls: u64, errors: u64) -> String {
    if calls == 0 {
        return "—".to_string();
    }
    let rate = calls.saturating_sub(errors).saturating_mul(100) / calls;
    format!("{rate}%")
}
