/// The dropdown's fixed height in visual lines, whenever it is open and
/// the frame has the room. The list used to size itself to its current
/// matches, so every keystroke that narrowed or widened the filter moved
/// the top edge — the eye chased the list instead of reading it. A fixed
/// budget (blank-padded at the top when matches run out) keeps both edges
/// still; wrapped descriptions spend from the same budget, so the count
/// of visible commands varies but the box never does.
const DROPDOWN_LINES: usize = 9;
/// Cells the transcript's glyph gutter occupies: the glyph cell plus one space.
///
/// Measured, not assumed: `Line::from("❯ ").width()` and
/// `Line::from("◆ ").width()` are both 2 under unicode-width (ratatui's
/// measure), so header text and continuation text start in the same column
/// in the buffer model. The caveat is the terminal, not the buffer: `❯`
/// (U+276F) has no width-1 guarantee in every font — a fallback font can
/// advance it as a wide glyph, and the crossterm backend writes buffer cells
/// sequentially assuming each advances one column, so on such a terminal
/// the header row's text drifts one column right while continuation rows
/// stay put. That drift was previously "fixed" by marking the glyph's space
/// cell skipped, which forces an absolute cursor move before the text — but
/// a skipped cell is never repainted, so on narrow-advance terminals (the
/// common case) it sat on screen as a permanent black notch in the ash band
/// after every `❯`/`◆`. A rare one-column drift on exotic fonts is the
/// lesser defect; the space cell is written and banded like every other.
const GLYPH_GUTTER: usize = 2;
/// A session name, only when a person chose it.
///
/// Generated ids — epoch stamps, uuid fragments, date slugs — are exactly the
/// noise this row used to be made of, so they are not printed. A name you typed
/// is an identity; a name we made up is the date.
fn named_session(app: &App) -> Option<String> {
    let name = app.name.trim();
    if name.is_empty()
        || name == crate::session::DEFAULT_SESSION
        || crate::session::is_generated_chat_name(name)
        || name.len() > 24
    {
        return None;
    }
    let shaped_like_an_id = name
        .chars()
        .all(|ch| ch.is_ascii_hexdigit() || matches!(ch, '-' | '_' | ':'))
        && name.chars().any(|ch| ch.is_ascii_digit());
    if shaped_like_an_id {
        return None;
    }
    Some(name.to_string())
}
/// The widest the usage meter may draw, in cells. Narrow rails shrink it
/// before they drop the percentage. Five cells is the compact bar the strip
/// and the rail share; the percentage is always text beside it.
const METER_CELLS: usize = 5;
const METER_MIN_CELLS: usize = 3;
