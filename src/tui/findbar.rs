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
//!
//! [`highlight_spans`] gives the char-index ranges of every
//! non-overlapping occurrence of the query inside one line, for
//! highlighting; [`FindBar::spans_for_line`] is that lookup gated on
//! [`FindBar::matches`].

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

    /// Highlight spans for `line_idx` in `lines`, or empty when that
    /// line is not one of [`FindBar::matches`].
    ///
    /// The gate is `matches`, not a fresh search of the line: a line
    /// handed in here that was not a match when [`FindBar::set_query`]
    /// last ran yields no spans even if its text contains the query,
    /// and a matching index past the end of `lines` yields none (the
    /// slice changed under the bar). For a gated-in line the spans are
    /// [`highlight_spans`] of the line against the current query, so
    /// they inherit its per-char lowercase limitation.
    pub fn spans_for_line(
        &self,
        line_idx: usize,
        lines: &[impl AsRef<str>],
    ) -> Vec<(usize, usize)> {
        if !self.matches.contains(&line_idx) {
            return Vec::new();
        }
        lines
            .get(line_idx)
            .map_or_else(Vec::new, |line| highlight_spans(line.as_ref(), &self.query))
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

/// Char-index ranges `(start, end)` of every occurrence of `query`
/// in `line`, for highlighting a matching line.
///
/// Ranges count chars of `line`, not bytes, and `end` is exclusive:
/// `start` is the char position the match begins at and the match
/// covers `end - start` chars, always the query's char count. An
/// empty query yields no spans, as does a query longer than the line
/// or one that never occurs. Nothing is trimmed.
///
/// Matches are found left to right and never overlap: after a match
/// the search resumes just past its end, so `"aa"` in `"aaa"` yields
/// only `(0, 2)` — the overlapping candidate at char 1 is skipped —
/// and in `"aaaa"` yields `(0, 2)` and `(2, 4)`.
///
/// Comparison is case-insensitive per char: each char of the line and
/// of the query is keyed by its whole `char::to_lowercase` expansion
/// and keys are compared as units, so no byte index is ever taken
/// inside a multi-byte char. Limitation: because expansions are
/// atomic per char, a char whose lowercase expansion is several chars
/// does not match the sequence of chars that expansion spells (nor
/// does that sequence match it), and context-sensitive mappings are
/// not applied — e.g. a capital sigma keys as `σ` wherever it stands,
/// unlike `str::to_lowercase`. A line can therefore be a
/// [`FindBar::matches`] entry (which searches with `str` lowercasing)
/// yet yield few or no spans here in those exotic cases.
pub fn highlight_spans(line: &str, query: &str) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }
    let line_keys: Vec<Vec<char>> = line.chars().map(|c| c.to_lowercase().collect()).collect();
    let query_keys: Vec<Vec<char>> = query.chars().map(|c| c.to_lowercase().collect()).collect();
    if query_keys.is_empty() || query_keys.len() > line_keys.len() {
        return Vec::new();
    }
    let mut spans = Vec::new();
    let mut start = 0;
    while start + query_keys.len() <= line_keys.len() {
        if line_keys[start..start + query_keys.len()] == query_keys[..] {
            spans.push((start, start + query_keys.len()));
            start += query_keys.len();
        } else {
            start += 1;
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_match() {
        assert_eq!(highlight_spans("hello world", "world"), vec![(6, 11)]);
        assert_eq!(highlight_spans("hello", "hell"), vec![(0, 4)]);
        assert_eq!(highlight_spans("hello", "hello"), vec![(0, 5)]);
    }

    #[test]
    fn multiple_matches() {
        assert_eq!(highlight_spans("foo bar foo", "foo"), vec![(0, 3), (8, 11)]);
        assert_eq!(highlight_spans("a a a", "a"), vec![(0, 1), (2, 3), (4, 5)]);
    }

    #[test]
    fn matches_do_not_overlap_and_scan_left_to_right() {
        // `aa` in `aaa`: the match at 0..2 wins; the search resumes at
        // char 2, where only one `a` remains, so there is no second span.
        assert_eq!(highlight_spans("aaa", "aa"), vec![(0, 2)]);
        assert_eq!(highlight_spans("aaaa", "aa"), vec![(0, 2), (2, 4)]);
        assert_eq!(highlight_spans("aaaaa", "aa"), vec![(0, 2), (2, 4)]);
    }

    #[test]
    fn matching_is_case_insensitive() {
        assert_eq!(
            highlight_spans("HeLLo hello", "hello"),
            vec![(0, 5), (6, 11)]
        );
        assert_eq!(highlight_spans("hello", "HELLO"), vec![(0, 5)]);
        assert_eq!(
            highlight_spans("FOO foo Foo", "fOo"),
            vec![(0, 3), (4, 7), (8, 11)]
        );
    }

    #[test]
    fn empty_query_yields_no_spans() {
        assert!(highlight_spans("hello", "").is_empty());
        assert!(highlight_spans("", "").is_empty());
        assert!(highlight_spans("", "x").is_empty());
    }

    #[test]
    fn no_match_and_longer_query_yield_no_spans() {
        assert!(highlight_spans("hello", "z").is_empty());
        assert!(highlight_spans("hi", "hello").is_empty());
    }

    #[test]
    fn unicode_line_uses_char_indices_not_bytes() {
        // `é` is two bytes and `🌍` is four, but each is one char, so
        // the second `héllo` starts at char 7, not at its byte offset.
        assert_eq!(
            highlight_spans("héllo 🌍héllo", "héllo"),
            vec![(0, 5), (7, 12)]
        );
        assert_eq!(highlight_spans("héllo 🌍héllo", "🌍h"), vec![(6, 8)]);
    }

    #[test]
    fn unicode_case_folding_matches_per_char() {
        assert_eq!(
            highlight_spans("Äpfel äPFEL", "äpfel"),
            vec![(0, 5), (6, 11)]
        );
        // `ẞ` lowercases to the single char `ß`, so the pair matches.
        assert_eq!(highlight_spans("ẞ", "ß"), vec![(0, 1)]);
    }

    #[test]
    fn multi_char_lowercase_expansion_is_atomic() {
        // `İ` lowercases to two chars (`i` + combining dot above).
        // Expansions are compared as whole per-char units, so that
        // sequence does not match the single char it expands from,
        // and vice versa — the documented limitation.
        assert!(highlight_spans("İ", "i").is_empty());
        assert!(highlight_spans("i\u{307}", "İ").is_empty());
        // The identical char still matches itself.
        assert_eq!(highlight_spans("İxİ", "İ"), vec![(0, 1), (2, 3)]);
    }

    #[test]
    fn spans_for_line_only_when_line_is_a_match() {
        let lines = ["foo bar", "nope", "bar foo foo"];
        let mut bar = FindBar::default();
        bar.set_query("foo", &lines);
        assert_eq!(bar.matches, vec![0, 2]);
        assert_eq!(bar.spans_for_line(0, &lines), vec![(0, 3)]);
        assert!(bar.spans_for_line(1, &lines).is_empty());
        assert_eq!(bar.spans_for_line(2, &lines), vec![(4, 7), (8, 11)]);
    }

    #[test]
    fn spans_for_line_is_gated_on_matches_not_a_fresh_search() {
        let mut bar = FindBar::default();
        bar.set_query("foo", &["alpha", "beta"]);
        assert!(bar.matches.is_empty());
        // The handed-in line contains the query, but it is not in
        // `matches`, so it yields no spans.
        assert!(bar.spans_for_line(0, &["foo here"]).is_empty());
    }

    #[test]
    fn spans_for_line_handles_stale_and_empty_cases() {
        let mut bar = FindBar::default();
        bar.set_query("foo", &["foo here"]);
        // Matching index, but the slice handed in no longer has that line.
        assert!(bar.spans_for_line(0, &[] as &[&str]).is_empty());
        assert!(bar.spans_for_line(9, &["foo here"]).is_empty());

        let mut empty = FindBar::default();
        empty.set_query("", &["foo here"]);
        assert!(empty.spans_for_line(0, &["foo here"]).is_empty());
    }
}
