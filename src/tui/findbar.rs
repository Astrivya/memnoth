//! Transcript find bar state: the query being typed and where it lands.
//!
//! Pure model only — no drawing, no key handling, no terminal IO. The
//! caller owns the transcript lines, the keys, and the scroll position;
//! this type owns the query, the cursor inside it, the lines that match,
//! and which match is current. The behaviour is therefore testable
//! without a terminal, and the frame stays a pure function of state.
//!
//! Matching is a case-insensitive substring search over the lines the
//! caller hands to [`FindBar::set_query`]: both query and line are
//! lowercased, then a plain substring test decides. A match is a whole
//! line, so [`FindBar::matches`] holds one 0-based index into the
//! caller's slice per matching line, however often the query occurs in
//! it. An empty query matches nothing: the bar can be open with nothing
//! searched for yet. Nothing is trimmed — a query of spaces searches
//! for spaces.

/// The find bar for the transcript: what was typed, where the cursor
/// sits in it, and which matching line is current.
///
/// `Default` is a closed bar with an empty query and no matches.
/// [`FindBar::open_with`] is the way in; [`FindBar::close`] is the way
/// out, and it clears nothing but `open`, so the last selected line
/// survives the close for the caller to leave the scroll position on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FindBar {
    /// The text being searched for, exactly as typed.
    pub query: String,
    /// Cursor position within `query`, counted in chars rather than
    /// bytes: `0` is before the first char, `query.chars().count()` is
    /// just past the last one. [`FindBar::set_query`] only clamps this
    /// into range; moving it while typing is the caller's editing.
    pub cursor_in_query: usize,
    /// 0-based indices into the line slice last handed to
    /// [`FindBar::set_query`], in line order: one entry per matching
    /// line.
    pub matches: Vec<usize>,
    /// Index into `matches` of the current match — the "2" in "match
    /// 2 of 5". `None` when there are no matches.
    /// [`FindBar::selected_line`] resolves it to a transcript line.
    pub selected: Option<usize>,
    /// Whether the bar is on screen. Only [`FindBar::open_with`] sets
    /// this and only [`FindBar::close`] clears it; searching and
    /// stepping through matches leave it alone.
    pub open: bool,
}

impl FindBar {
    /// Open a bar seeded with `query`, cursor just past its last char.
    ///
    /// No search has run yet: `matches` is empty and `selected` is
    /// `None` until [`FindBar::set_query`] is called with the
    /// transcript lines.
    pub fn open_with(query: &str) -> Self {
        Self {
            query: query.to_string(),
            cursor_in_query: query.chars().count(),
            matches: Vec::new(),
            selected: None,
            open: true,
        }
    }

    /// Replace the query and recompute `matches` against `lines`.
    ///
    /// The search is a case-insensitive substring test per line (see
    /// the module docs); an empty query matches nothing. The cursor is
    /// clamped into the new query's char range and otherwise left
    /// where it was, and the selection resets to the first match (or
    /// `None` when nothing matches), so a fresh result set is reported
    /// from its top. `open` is not touched.
    pub fn set_query(&mut self, query: &str, lines: &[impl AsRef<str>]) {
        self.query = query.to_string();
        let char_count = self.query.chars().count();
        if self.cursor_in_query > char_count {
            self.cursor_in_query = char_count;
        }
        if self.query.is_empty() {
            self.matches.clear();
            self.selected = None;
            return;
        }
        let needle = self.query.to_lowercase();
        self.matches = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.as_ref().to_lowercase().contains(needle.as_str()))
            .map(|(index, _)| index)
            .collect();
        self.selected = (!self.matches.is_empty()).then_some(0);
    }

    /// The transcript line of the current match, if any.
    pub fn selected_line(&self) -> Option<usize> {
        self.selected
            .and_then(|index| self.matches.get(index).copied())
    }

    /// Step to the next match, wrapping from the last back to the
    /// first. With no selection yet the first match becomes current.
    /// Returns the line stepped to, or `None` when nothing matches.
    pub fn next_match(&mut self) -> Option<usize> {
        let len = self.matches.len();
        if len == 0 {
            self.selected = None;
            return None;
        }
        let index = self.selected.map_or(0, |current| (current % len + 1) % len);
        self.selected = Some(index);
        Some(self.matches[index])
    }

    /// Step to the previous match, wrapping from the first back to
    /// the last. With no selection yet the last match becomes
    /// current. Returns the line stepped to, or `None` when nothing
    /// matches.
    pub fn prev_match(&mut self) -> Option<usize> {
        let len = self.matches.len();
        if len == 0 {
            self.selected = None;
            return None;
        }
        let index = match self.selected {
            Some(current) => {
                let current = current % len;
                if current == 0 { len - 1 } else { current - 1 }
            }
            None => len - 1,
        };
        self.selected = Some(index);
        Some(self.matches[index])
    }

    /// Close the bar, preserving everything else.
    ///
    /// Only `open` changes: the query, cursor, matches and selection
    /// stay exactly as they were, so the bar can be read after closing
    /// or reopened later. Returns the last selected line — where the
    /// caller leaves the scroll position — or `None` when no match
    /// was selected.
    pub fn close(&mut self) -> Option<usize> {
        self.open = false;
        self.selected_line()
    }
}
