/// The theme the environment asks for, if it asks for one.
///
/// `NO_COLOR` (set to anything non-empty) is the cross-tool convention, and
/// `TERM=dumb` says the terminal cannot do it. Both were advertised in the help
/// screen while nothing read them, which is the worst of both worlds: a person
/// who needs plain text got escape codes and a key that did nothing.
///
pub fn theme_for(no_color: Option<&str>, term: Option<&str>) -> Option<Theme> {
    if no_color.is_some_and(|value| !value.is_empty()) {
        return Some(Theme::NoColor);
    }
    if term.is_some_and(|value| value.eq_ignore_ascii_case("dumb")) {
        return Some(Theme::NoColor);
    }
    None
}
/// Remove every colour from a finished frame.
///
/// Stripping here rather than at each call site is what makes `no-color` true
/// everywhere: 63 places in `ui.rs` pick a colour, and a theme that is applied
/// by remembering all of them is a theme that will be wrong somewhere.
/// Modifiers (bold, reversal) are kept — they are the part a plain terminal and
/// a screen reader can still use to tell one row from another.
pub fn strip_colors(buffer: &mut Buffer) {
    let area = *buffer.area();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = &mut buffer[(x, y)];
            cell.set_fg(Color::Reset);
            cell.set_bg(Color::Reset);
        }
    }
}
/// Clear a rectangle and fill it with the palette background it belongs to.
///
/// `ratatui::widgets::Clear` resets cells to the terminal default; once the
/// frame paints `canvas`, every popup or inline clear that does not restore its
/// own background would punch a terminal-coloured hole through the theme. One
/// helper keeps the clear-and-fill pair impossible to separate by accident.
/// `NoColor` keeps the plain clear because its background is `Reset`.
pub fn clear_with(frame: &mut Frame, rect: Rect, bg: Color) {
    frame.render_widget(Clear, rect);
    if bg != Color::Reset {
        frame.render_widget(Block::default().style(Style::default().bg(bg)), rect);
    }
}
/// The colour of the composer's mode border for the two axes.
///
/// Interaction accent (prompt glyph, attachment chips) stays `t.accent`; only
/// this signal encodes mode/autonomy. Build/Ask/Review are calm accent states;
/// Plan and Debug are cautions; any raised autonomy (`accept-edits`, `auto`)
/// borrows the warning role because it is the riskier axis.
pub fn mode_signal(mode: Mode, autonomy: Autonomy, t: Tokens) -> Color {
    if autonomy != Autonomy::Ask {
        return t.warning;
    }
    match mode {
        Mode::Plan | Mode::Debug => t.warning,
        Mode::Ask | Mode::Build | Mode::Review => t.accent,
    }
}
fn luminance(color: Color) -> Option<f64> {
    let Color::Rgb(r, g, b) = color else {
        return None;
    };
    let channel = |value: u8| {
        let value = value as f64 / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    Some(0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b))
}
/// The WCAG contrast ratio of two colours, 1:1 to 21:1.
///
/// `None` when either side is not a true colour: an ANSI name or `Reset` has no
/// luminance, and guessing one would be worse than skipping the check.
pub fn contrast(a: Color, b: Color) -> Option<f64> {
    let (a, b) = (luminance(a)?, luminance(b)?);
    let (high, low) = (a.max(b), a.min(b));
    Some((high + 0.05) / (low + 0.05))
}
/// Lift `color` toward `toward` until it clears `ratio` against `against`.
///
/// Straight-line mixing in sRGB, in small steps, so the result is the smallest
/// change that passes rather than a jump to white or black.
fn lift(color: Color, against: Color, toward: Color, ratio: f64) -> Color {
    if contrast(color, against).is_none_or(|found| found >= ratio) {
        return color;
    }
    let (Color::Rgb(r, g, b), Color::Rgb(tr, tg, tb)) = (color, toward) else {
        return color;
    };
    let mix = |a: u8, b: u8, step: f64| (a as f64 + (b as f64 - a as f64) * step).round() as u8;
    for step in 1..=32 {
        let at = step as f64 / 32.0;
        let candidate = Color::Rgb(mix(r, tr, at), mix(g, tg, at), mix(b, tb, at));
        if contrast(candidate, against).is_some_and(|found| found >= ratio) {
            return candidate;
        }
    }
    toward
}
/// Make a text/background pair readable, moving whichever side has to move.
///
/// Solarized's blue selection is the case that forces this: `#002b36` on
/// `#268bd2` is 3.68:1, white on it is 3.5:1, and no amount of text nudging
/// clears 4.5. The chip has to deepen, which keeps the blue the theme is known
/// for while making the row legible.
fn readable_pair(fg: Color, bg: Color, ratio: f64) -> (Color, Color) {
    if contrast(fg, bg).is_none_or(|found| found >= ratio) {
        return (fg, bg);
    }
    let white = Color::Rgb(255, 255, 255);
    let black = Color::Rgb(0, 0, 0);
    for toward in [white, black] {
        let lifted = lift(fg, bg, toward, ratio);
        if contrast(lifted, bg).is_some_and(|found| found >= ratio) {
            return (lifted, bg);
        }
    }
    // Neither direction of ink works, so the surface moves away from the ink.
    let ink = if contrast(white, bg).unwrap_or(0.0) >= contrast(black, bg).unwrap_or(0.0) {
        lift(fg, bg, white, ratio)
    } else {
        lift(fg, bg, black, ratio)
    };
    let away = if ink == black { white } else { black };
    (ink, lift(bg, ink, away, ratio))
}
