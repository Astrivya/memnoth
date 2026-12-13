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
//!
//! [`FindHistory`] is the recall list of past queries, oldest first:
//! pushing a query records it (consecutive duplicates collapse, a
//! blank query is refused without touching any state), and recalling
//! walks it older or newer from the newest entry, with walking past
//! the newest returning to the not-recalling state.
//! [`FindBar::submit`] records the current query in a `FindHistory`
//! (via [`FindHistory::push_recent`], capped by the caller-supplied
//! cap) and closes the bar; [`FindBar::apply_recalled`] installs a
//! recalled query, recomputing matches with the cursor at the end,
//! while a `None` recalled value leaves the bar untouched.
//! [`FindBar::status_text`] renders the match position for display:
//! empty when closed, `"no matches"` when open with no current match
//! (including an empty query, whose `matches` are empty), and
//! `"{current} of {total}"` when a match is current.
//! [`FindBar::clear`] resets the query, cursor, matches and selection
//! without touching `open`; [`FindHistory`] is external to the bar
//! and is never touched by `clear`.
//! [`FindBar::move_cursor_left`] and [`FindBar::move_cursor_right`]
//! step the cursor within the query by one char, clamped to the
//! query's char range, without recomputing matches or changing the
//! selection. [`FindBar::reopen_last`] opens the bar and applies the
//! newest [`FindHistory`] entry when there is one; with an empty
//! history it only opens the bar, leaving the current query and
//! search state unchanged.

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
    /// into range and otherwise leaves it where it was;
    /// [`FindBar::move_cursor_left`] and [`FindBar::move_cursor_right`]
    /// step it one char at a time, likewise clamped.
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

    /// Step the cursor one char to the left, returning the new cursor.
    ///
    /// The cursor is counted in chars, not bytes, and the result is
    /// clamped to `[0, query.chars().count()]`: at `0` it stays at `0`.
    /// Only `cursor_in_query` changes — the query is not edited,
    /// `matches` are not recomputed, and the selection and `open` are
    /// untouched, so moving the cursor never affects which lines match
    /// or which match is current.
    pub fn move_cursor_left(&mut self) -> usize {
        let char_count = self.query.chars().count();
        self.cursor_in_query = self.cursor_in_query.saturating_sub(1).min(char_count);
        self.cursor_in_query
    }

    /// Step the cursor one char to the right, returning the new cursor.
    ///
    /// The cursor is counted in chars, not bytes, and the result is
    /// clamped to `[0, query.chars().count()]`: just past the last char
    /// it stays there. Only `cursor_in_query` changes — the query is
    /// not edited, `matches` are not recomputed, and the selection and
    /// `open` are untouched, so moving the cursor never affects which
    /// lines match or which match is current.
    pub fn move_cursor_right(&mut self) -> usize {
        let char_count = self.query.chars().count();
        self.cursor_in_query = self.cursor_in_query.saturating_add(1).min(char_count);
        self.cursor_in_query
    }

    /// The transcript line of the current match, if any.
    pub fn selected_line(&self) -> Option<usize> {
        self.selected
            .and_then(|index| self.matches.get(index).copied())
    }

    /// Number of matching lines currently held in [`FindBar::matches`].
    ///
    /// A pure read of the search state: no search is run and nothing is
    /// changed. This is `matches.len()` — `0` before any search, after
    /// an empty query and after [`FindBar::clear`], and otherwise the
    /// count from the last [`FindBar::set_query`].
    pub fn match_count(&self) -> usize {
        self.matches.len()
    }

    /// Whether a match is currently selected.
    ///
    /// A pure read of the search state: `true` exactly when
    /// [`FindBar::selected`] is `Some`. Through the constructor and
    /// search methods a selection exists only when there is a match,
    /// so this is `false` before any search, when a search matched
    /// nothing, and after [`FindBar::clear`]. Closing the bar preserves
    /// the selection, so a closed bar may still report `true`.
    pub fn has_selection(&self) -> bool {
        self.selected.is_some()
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

    /// Text summarising the current match, for display beside the query.
    ///
    /// A closed bar yields an empty string, whatever its query,
    /// matches and selection: there is nothing to report while the
    /// bar is off screen. An open bar with a current match yields
    /// `"{selected + 1} of {total}"` — the 1-based position of the
    /// selected index within `matches` over the total match count.
    ///
    /// An open bar with no current match yields `"no matches"`. That
    /// is the state after a search that matched nothing, and also
    /// the state of an open bar with an empty query:
    /// [`FindBar::set_query`] leaves `matches` empty (and `selected`
    /// `None`) for an empty query, so an empty query reports
    /// `"no matches"` rather than a search result. Through the
    /// constructor and search methods a non-empty `matches` always
    /// carries a valid `selected`; a manually assembled bar with
    /// matches but no valid selection likewise reports
    /// `"no matches"` instead of inventing a position.
    pub fn status_text(&self) -> String {
        if !self.open {
            return String::new();
        }
        match self.selected {
            Some(index) if index < self.matches.len() => {
                format!("{} of {}", index + 1, self.matches.len())
            }
            _ => "no matches".to_string(),
        }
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

    /// Clear the query and search state, leaving `open` untouched.
    ///
    /// Resets `query` to empty, `cursor_in_query` to `0`, `matches`
    /// to empty and `selected` to `None` — the query/matches state of
    /// a freshly opened empty bar, without changing whether the bar
    /// is on screen: an open bar stays open (and then reports
    /// `"no matches"` via [`FindBar::status_text`]), a closed bar
    /// stays closed. History is external to the bar and is not
    /// touched: this neither records the cleared query nor removes
    /// anything from a [`FindHistory`], which the caller continues
    /// to own.
    pub fn clear(&mut self) {
        self.query.clear();
        self.cursor_in_query = 0;
        self.matches.clear();
        self.selected = None;
    }

    /// Record the current query in `history`, close the bar, and
    /// return the last selected line.
    ///
    /// The recording is [`FindHistory::push_recent`] with the
    /// caller-supplied `cap`: the query is stored exactly as typed,
    /// a blank query is refused (leaving `history` untouched), a
    /// consecutive duplicate collapses, entries beyond `cap` are
    /// dropped oldest-first, and an accepted push resets the
    /// history's recall cursor. The bar is then closed via
    /// [`FindBar::close`], which changes only `open` — query,
    /// cursor, matches and selection are preserved — so the return
    /// value is the selected line from before the close, or `None`
    /// when no match was selected. A refused blank query still
    /// closes the bar.
    pub fn submit(&mut self, history: &mut FindHistory, cap: usize) -> Option<usize> {
        history.push_recent(&self.query, cap);
        self.close()
    }

    /// Install a recalled query and return the new selected line.
    ///
    /// With `Some(recalled)` the query is replaced through
    /// [`FindBar::set_query`]: matches are recomputed against
    /// `lines` and the selection resets to the first match (or
    /// `None` when nothing matches). Unlike `set_query`, which
    /// only clamps the cursor, the cursor is then moved to just
    /// past the last char of the recalled query. `open` is not
    /// touched. Recalling an empty string therefore clears the
    /// matches and leaves the cursor at `0`.
    ///
    /// With `None` — nothing to recall, or recall walked past the
    /// newest entry — this is a strict no-op: query, cursor,
    /// matches, selection and `open` are all left exactly as they
    /// were, `lines` is ignored, and the current
    /// [`FindBar::selected_line`] is returned.
    pub fn apply_recalled(
        &mut self,
        recalled: Option<&str>,
        lines: &[impl AsRef<str>],
    ) -> Option<usize> {
        let Some(recalled) = recalled else {
            return self.selected_line();
        };
        self.set_query(recalled, lines);
        self.cursor_in_query = self.query.chars().count();
        self.selected_line()
    }

    /// Open the bar and apply the newest recorded query, if any.
    ///
    /// `open` is set to `true` first, so a closed bar is reopened and
    /// an already-open bar stays open. When `history` has an entry,
    /// the newest one is installed through [`FindBar::apply_recalled`]
    /// with `Some(newest)`: the query is replaced, matches are
    /// recomputed against `lines`, the selection resets to the first
    /// match and the cursor moves to just past the recalled query's
    /// last char. With an empty history `apply_recalled` receives
    /// `None` and is a strict no-op, so the bar opens with its current
    /// query, cursor, matches and selection untouched — `lines` is
    /// ignored and nothing is recomputed.
    ///
    /// Returns the selected line after the reopen: the first match of
    /// the recalled query when history is non-empty, or the bar's
    /// existing selection when it is empty (and `None` when no match
    /// is selected).
    pub fn reopen_last(
        &mut self,
        history: &FindHistory,
        lines: &[impl AsRef<str>],
    ) -> Option<usize> {
        self.open = true;
        self.apply_recalled(history.entries.last().map(String::as_str), lines)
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

/// Past find queries available for recall, oldest first:
/// `entries[0]` is the oldest query and `entries.last()` the newest.
///
/// `cursor` is the index into `entries` of the entry currently being
/// recalled, or `None` when not recalling — the state after a push
/// and after [`FindHistory::recall_newer`] walks past the newest
/// entry. `Default` is an empty history, not recalling.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FindHistory {
    /// Recorded queries, oldest first, exactly as pushed (see
    /// [`FindHistory::push`]).
    pub entries: Vec<String>,
    /// Index into `entries` of the recalled entry, or `None` when
    /// not recalling any entry.
    pub cursor: Option<usize>,
}

impl FindHistory {
    /// An empty history, not recalling. Same as `FindHistory::default()`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record `query` as the newest entry.
    ///
    /// The query is stored exactly as given — nothing is trimmed or
    /// case-folded, so `" foo "` and `"foo"` are different entries.
    /// A blank query (empty or all whitespace) is refused as a strict
    /// no-op: neither `entries` nor `cursor` changes. A query equal
    /// to the current newest entry is not appended again (consecutive
    /// duplicates collapse), though a non-consecutive repeat is.
    ///
    /// Any non-blank push — including one collapsed as a consecutive
    /// duplicate — resets `cursor` to `None`, so the next
    /// [`FindHistory::recall_older`] starts again from the newest
    /// entry. There is no length limit here; see
    /// [`FindHistory::push_recent`] for the capped form.
    pub fn push(&mut self, query: &str) {
        self.push_inner(query, None);
    }

    /// Record `query` as the newest entry, keeping at most `cap`
    /// entries by dropping the oldest beyond the cap.
    ///
    /// Blank handling, verbatim storage, consecutive-duplicate
    /// collapsing and the cursor reset are exactly as in
    /// [`FindHistory::push`]; the cap is enforced after the append,
    /// so an accepted call leaves `entries.len() <= cap`. A cap of
    /// `0` therefore retains nothing.
    pub fn push_recent(&mut self, query: &str, cap: usize) {
        self.push_inner(query, Some(cap));
    }

    fn push_inner(&mut self, query: &str, cap: Option<usize>) {
        // Blank is the only refused input, and refusing it must not
        // disturb recall state either: a blank push is a no-op.
        if query.trim().is_empty() {
            return;
        }
        if self.entries.last().map(String::as_str) != Some(query) {
            self.entries.push(query.to_string());
        }
        if let Some(cap) = cap {
            let excess = self.entries.len().saturating_sub(cap);
            if excess > 0 {
                self.entries.drain(..excess);
            }
        }
        self.cursor = None;
    }

    /// Recall the next older entry, returning it.
    ///
    /// From the not-recalling state this returns the newest entry;
    /// each further call steps one entry older. At the oldest entry
    /// it stays there: the cursor remains on it and the same entry is
    /// returned again. Returns `None` only when there are no entries.
    pub fn recall_older(&mut self) -> Option<&str> {
        if self.entries.is_empty() {
            self.cursor = None;
            return None;
        }
        let next = match self.cursor {
            // `saturating_sub` is what makes the walk stay at the
            // oldest entry (index 0) instead of falling off.
            Some(current) if current < self.entries.len() => current.saturating_sub(1),
            _ => self.entries.len() - 1,
        };
        self.cursor = Some(next);
        self.entries.get(next).map(String::as_str)
    }

    /// Recall the next newer entry, returning it.
    ///
    /// Each call steps one entry newer from the recalled position.
    /// Walking past the newest entry returns `None` and resets
    /// `cursor` to `None` — the not-recalling state the caller can
    /// treat as "back to the current query". Calling it while not
    /// recalling likewise returns `None`, as does calling it (in any
    /// state) with no entries.
    pub fn recall_newer(&mut self) -> Option<&str> {
        let current = self.cursor?;
        let next = current.saturating_add(1);
        if next >= self.entries.len() {
            self.cursor = None;
            return None;
        }
        self.cursor = Some(next);
        self.entries.get(next).map(String::as_str)
    }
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

    #[test]
    fn push_records_oldest_first_and_collapses_consecutive_duplicates() {
        let mut history = FindHistory::default();
        history.push("alpha");
        history.push("alpha");
        history.push("beta");
        // Only consecutive duplicates collapse: a repeat after a
        // different newest entry is recorded again.
        history.push("alpha");
        assert_eq!(history.entries, vec!["alpha", "beta", "alpha"]);
        assert_eq!(history.cursor, None);
    }

    #[test]
    fn push_stores_query_as_given() {
        let mut history = FindHistory::default();
        history.push("  Foo  ");
        // No trimming and no case-folding: this is a different entry,
        // not a consecutive duplicate of the padded one.
        history.push("foo");
        assert_eq!(history.entries, vec!["  Foo  ", "foo"]);
    }

    #[test]
    fn blank_push_is_ignored_without_touching_state() {
        let mut history = FindHistory::default();
        history.push("");
        history.push("   ");
        assert!(history.entries.is_empty());
        assert_eq!(history.cursor, None);

        history.push("alpha");
        history.push("beta");
        assert_eq!(history.recall_older(), Some("beta"));
        assert_eq!(history.cursor, Some(1));
        // A refused blank push must not reset an in-progress recall.
        history.push("");
        history.push(" \t ");
        assert_eq!(history.entries, vec!["alpha", "beta"]);
        assert_eq!(history.cursor, Some(1));
    }

    #[test]
    fn push_resets_cursor_after_recall() {
        let mut history = FindHistory::default();
        history.push("alpha");
        history.push("beta");
        assert_eq!(history.recall_older(), Some("beta"));
        assert_eq!(history.recall_older(), Some("alpha"));
        assert_eq!(history.cursor, Some(0));

        history.push("gamma");
        assert_eq!(history.cursor, None);
        // Recall therefore starts again from the newest entry.
        assert_eq!(history.recall_older(), Some("gamma"));
    }

    #[test]
    fn recall_older_walks_from_newest_and_stays_at_oldest() {
        let mut history = FindHistory::default();
        assert_eq!(history.recall_older(), None);
        assert_eq!(history.cursor, None);

        history.push("alpha");
        history.push("beta");
        history.push("gamma");
        assert_eq!(history.recall_older(), Some("gamma"));
        assert_eq!(history.cursor, Some(2));
        assert_eq!(history.recall_older(), Some("beta"));
        assert_eq!(history.cursor, Some(1));
        assert_eq!(history.recall_older(), Some("alpha"));
        assert_eq!(history.cursor, Some(0));
        // At the oldest entry the walk stops moving instead of
        // falling off the front.
        assert_eq!(history.recall_older(), Some("alpha"));
        assert_eq!(history.cursor, Some(0));
    }

    #[test]
    fn recall_newer_walks_back_and_past_newest_clears_cursor() {
        let mut history = FindHistory::default();
        // Not recalling: newer has nowhere to go.
        assert_eq!(history.recall_newer(), None);
        assert_eq!(history.cursor, None);

        history.push("alpha");
        history.push("beta");
        history.push("gamma");
        assert_eq!(history.recall_newer(), None);
        assert_eq!(history.cursor, None);

        assert_eq!(history.recall_older(), Some("gamma"));
        assert_eq!(history.recall_older(), Some("beta"));
        assert_eq!(history.recall_newer(), Some("gamma"));
        assert_eq!(history.cursor, Some(2));
        // Past the newest entry: back to not recalling.
        assert_eq!(history.recall_newer(), None);
        assert_eq!(history.cursor, None);
        assert_eq!(history.recall_newer(), None);
        assert_eq!(history.cursor, None);
        // And older from there starts at the newest again.
        assert_eq!(history.recall_older(), Some("gamma"));
    }

    #[test]
    fn push_recent_evicts_oldest_beyond_cap() {
        let mut history = FindHistory::default();
        history.push_recent("alpha", 2);
        history.push_recent("beta", 2);
        assert_eq!(history.entries, vec!["alpha", "beta"]);
        history.push_recent("gamma", 2);
        assert_eq!(history.entries, vec!["beta", "gamma"]);
        history.push_recent("delta", 2);
        assert_eq!(history.entries, vec!["gamma", "delta"]);
        assert_eq!(history.cursor, None);
    }

    #[test]
    fn push_recent_collapses_duplicate_without_growing_past_cap() {
        let mut history = FindHistory::default();
        history.push_recent("alpha", 2);
        history.push_recent("beta", 2);
        history.push_recent("beta", 2);
        assert_eq!(history.entries, vec!["alpha", "beta"]);
        assert_eq!(history.cursor, None);
    }

    #[test]
    fn push_recent_with_zero_cap_retains_nothing() {
        let mut history = FindHistory::default();
        history.push_recent("alpha", 0);
        assert!(history.entries.is_empty());
        assert_eq!(history.cursor, None);
        assert_eq!(history.recall_older(), None);
    }

    #[test]
    fn submit_records_query_closes_bar_and_returns_selected_line() {
        let lines = ["foo a", "bar", "foo b"];
        let mut history = FindHistory::default();
        history.push("alpha");
        history.push("beta");

        let mut bar = FindBar::open_with("foo");
        bar.set_query("foo", &lines);
        // Move off the first match so the return value is plainly
        // the current selection, not just the first match.
        assert_eq!(bar.next_match(), Some(2));

        let returned = bar.submit(&mut history, 2);
        assert_eq!(returned, Some(2));
        assert!(!bar.open);
        // The query went through the capped push: with a cap of 2
        // the oldest entry was evicted to make room for it.
        assert_eq!(history.entries, vec!["beta", "foo"]);
        assert_eq!(history.cursor, None);
        // Closing preserves the rest of the bar state.
        assert_eq!(bar.query, "foo");
        assert_eq!(bar.matches, vec![0, 2]);
        assert_eq!(bar.selected_line(), Some(2));
    }

    #[test]
    fn apply_recalled_older_query_recomputes_matches_and_selection() {
        let lines = ["alpha one", "beta one", "Alpha two", "beta two", "gamma"];
        let mut history = FindHistory::default();
        history.push("alpha");
        history.push("beta");

        let mut bar = FindBar::open_with("beta");
        bar.set_query("beta", &lines);
        assert_eq!(bar.next_match(), Some(3));
        // Simulate a mid-edit cursor; applying a recalled query
        // must move it to the end, not merely clamp it.
        bar.cursor_in_query = 1;

        // Walk to the older of the two recorded queries.
        assert_eq!(history.recall_older(), Some("beta"));
        let recalled = history.recall_older();
        let returned = bar.apply_recalled(recalled, &lines);

        assert_eq!(returned, Some(0));
        assert_eq!(bar.query, "alpha");
        // Matches were recomputed for the recalled query
        // (case-insensitively) and selection reset to its first.
        assert_eq!(bar.matches, vec![0, 2]);
        assert_eq!(bar.selected, Some(0));
        assert_eq!(bar.cursor_in_query, "alpha".chars().count());
        // Applying a recall neither opens nor closes the bar.
        assert!(bar.open);
    }

    #[test]
    fn apply_recalled_none_is_a_noop_returning_current_line() {
        let lines = ["beta one", "alpha", "beta two"];
        let mut bar = FindBar::open_with("beta");
        bar.set_query("beta", &lines);
        assert_eq!(bar.next_match(), Some(2));
        bar.cursor_in_query = 2;
        let before = bar.clone();

        // A different slice is handed in on purpose: a no-op must
        // not recompute anything against it.
        let returned = bar.apply_recalled(None, &["beta only line"]);
        assert_eq!(returned, Some(2));
        assert_eq!(bar, before);
    }

    #[test]
    fn status_text_is_empty_when_closed() {
        // The default bar is closed.
        assert_eq!(FindBar::default().status_text(), "");
        let lines = ["foo a", "bar", "foo b"];
        let mut bar = FindBar::open_with("foo");
        bar.set_query("foo", &lines);
        bar.close();
        // Closing preserves matches and selection, but a closed bar
        // still reports nothing.
        assert_eq!(bar.matches, vec![0, 2]);
        assert_eq!(bar.selected, Some(0));
        assert_eq!(bar.status_text(), "");
    }

    #[test]
    fn status_text_reports_no_matches_when_open_without_matches() {
        let lines = ["alpha", "beta"];
        let mut bar = FindBar::open_with("zzz");
        // Open, but no search has run yet.
        assert_eq!(bar.status_text(), "no matches");
        bar.set_query("zzz", &lines);
        assert!(bar.matches.is_empty());
        assert_eq!(bar.status_text(), "no matches");
    }

    #[test]
    fn status_text_reports_no_matches_for_open_empty_query() {
        let lines = ["alpha", "beta"];
        let mut bar = FindBar::open_with("");
        assert_eq!(bar.status_text(), "no matches");
        // An empty query leaves `matches` empty, so the open bar
        // reports `no matches` rather than a position.
        bar.set_query("", &lines);
        assert!(bar.matches.is_empty());
        assert_eq!(bar.status_text(), "no matches");
    }

    #[test]
    fn status_text_reports_first_of_n_matches() {
        let lines = ["foo a", "bar", "foo b", "baz", "foo c"];
        let mut bar = FindBar::open_with("foo");
        bar.set_query("foo", &lines);
        assert_eq!(bar.matches, vec![0, 2, 4]);
        assert_eq!(bar.status_text(), "1 of 3");
    }

    #[test]
    fn status_text_increments_after_next_match() {
        let lines = ["foo a", "bar", "foo b", "baz", "foo c"];
        let mut bar = FindBar::open_with("foo");
        bar.set_query("foo", &lines);
        assert_eq!(bar.status_text(), "1 of 3");
        assert_eq!(bar.next_match(), Some(2));
        assert_eq!(bar.status_text(), "2 of 3");
        assert_eq!(bar.next_match(), Some(4));
        assert_eq!(bar.status_text(), "3 of 3");
    }

    #[test]
    fn status_text_shows_last_after_prev_match_wraps() {
        let lines = ["foo a", "bar", "foo b", "baz", "foo c"];
        let mut bar = FindBar::open_with("foo");
        bar.set_query("foo", &lines);
        assert_eq!(bar.status_text(), "1 of 3");
        // Stepping back from the first match wraps to the last.
        assert_eq!(bar.prev_match(), Some(4));
        assert_eq!(bar.status_text(), "3 of 3");
    }

    #[test]
    fn status_text_reports_no_matches_without_a_valid_selection() {
        // Manually assembled states the search methods never produce:
        // a position is only reported for a selection that indexes
        // into `matches`.
        let mut bar = FindBar::open_with("foo");
        bar.matches = vec![0, 2];
        assert_eq!(bar.status_text(), "no matches");
        bar.selected = Some(99);
        assert_eq!(bar.status_text(), "no matches");
    }

    #[test]
    fn clear_after_matches_and_next_resets_query_cursor_matches_and_selection() {
        let lines = ["foo a", "bar", "foo b", "baz", "foo c"];
        let mut history = FindHistory::default();
        history.push("foo");
        let history_before = history.clone();

        let mut bar = FindBar::open_with("foo");
        bar.set_query("foo", &lines);
        assert_eq!(bar.next_match(), Some(2));
        assert_eq!(bar.selected, Some(1));
        assert_eq!(bar.status_text(), "2 of 3");
        // Mid-edit cursor, so the reset to 0 is observable.
        bar.cursor_in_query = 1;

        bar.clear();

        assert_eq!(bar.query, "");
        assert_eq!(bar.cursor_in_query, 0);
        assert!(bar.matches.is_empty());
        assert_eq!(bar.selected, None);
        assert_eq!(bar.selected_line(), None);
        assert!(bar.open);
        assert_eq!(bar.status_text(), "no matches");
        // History is external: clearing the bar neither records
        // the cleared query nor alters recorded entries.
        assert_eq!(history, history_before);
        assert_eq!(bar.next_match(), None);
        assert_eq!(bar.selected, None);
    }

    #[test]
    fn clear_preserves_open_flag_both_ways() {
        let lines = ["foo a", "foo b"];

        let mut open_bar = FindBar::open_with("foo");
        open_bar.set_query("foo", &lines);
        assert_eq!(open_bar.next_match(), Some(1));
        open_bar.clear();
        assert!(open_bar.open);
        assert_eq!(open_bar.query, "");
        assert_eq!(open_bar.selected_line(), None);
        assert_eq!(open_bar.status_text(), "no matches");

        let mut closed_bar = FindBar::open_with("foo");
        closed_bar.set_query("foo", &lines);
        closed_bar.close();
        assert!(!closed_bar.open);
        closed_bar.clear();
        assert!(!closed_bar.open);
        assert_eq!(closed_bar.query, "");
        assert_eq!(closed_bar.cursor_in_query, 0);
        assert!(closed_bar.matches.is_empty());
        assert_eq!(closed_bar.selected, None);
        assert_eq!(closed_bar.selected_line(), None);
        assert_eq!(closed_bar.status_text(), "");
    }

    #[test]
    fn move_cursor_left_at_zero_stays_at_zero() {
        let mut bar = FindBar::open_with("foo");
        bar.cursor_in_query = 0;
        assert_eq!(bar.move_cursor_left(), 0);
        assert_eq!(bar.cursor_in_query, 0);

        // An empty query has nowhere to move in either direction.
        let mut empty = FindBar::default();
        assert_eq!(empty.move_cursor_left(), 0);
        assert_eq!(empty.move_cursor_right(), 0);
        assert_eq!(empty.cursor_in_query, 0);
    }

    #[test]
    fn move_cursor_right_at_end_stays_at_end() {
        let mut bar = FindBar::open_with("foo");
        assert_eq!(bar.cursor_in_query, 3);
        assert_eq!(bar.move_cursor_right(), 3);
        assert_eq!(bar.cursor_in_query, 3);

        // A manually assembled out-of-range cursor is clamped back
        // into the query's char range by either move.
        bar.cursor_in_query = 99;
        assert_eq!(bar.move_cursor_right(), 3);
        bar.cursor_in_query = 99;
        assert_eq!(bar.move_cursor_left(), 3);
    }

    #[test]
    fn move_cursor_steps_by_one_char_in_the_middle_without_touching_search_state() {
        let lines = ["foo a", "bar", "foo b"];
        let mut bar = FindBar::open_with("foo");
        bar.set_query("foo", &lines);
        assert_eq!(bar.next_match(), Some(2));
        bar.cursor_in_query = 1;

        assert_eq!(bar.move_cursor_left(), 0);
        assert_eq!(bar.cursor_in_query, 0);
        assert_eq!(bar.move_cursor_right(), 1);
        assert_eq!(bar.move_cursor_right(), 2);
        assert_eq!(bar.move_cursor_right(), 3);
        assert_eq!(bar.cursor_in_query, 3);

        // Moving the cursor edits nothing and recomputes nothing:
        // matches, selection and status are exactly as they were.
        assert_eq!(bar.query, "foo");
        assert_eq!(bar.matches, vec![0, 2]);
        assert_eq!(bar.selected, Some(1));
        assert_eq!(bar.selected_line(), Some(2));
        assert!(bar.open);
        assert_eq!(bar.status_text(), "2 of 2");
    }

    #[test]
    fn move_cursor_uses_char_count_for_unicode_query() {
        // Six chars but ten bytes: `é` is two bytes and the globe
        // is four, so the bound is the char count, not the byte len.
        let mut bar = FindBar::open_with("héllo🌍");
        assert!(bar.query.len() > 6);
        assert_eq!(bar.cursor_in_query, 6);

        assert_eq!(bar.move_cursor_right(), 6);
        assert_eq!(bar.move_cursor_left(), 5);
        assert_eq!(bar.move_cursor_left(), 4);
        assert_eq!(bar.move_cursor_right(), 5);
        assert_eq!(bar.move_cursor_right(), 6);
        assert_eq!(bar.move_cursor_right(), 6);
        assert_eq!(bar.cursor_in_query, 6);
    }

    #[test]
    fn move_cursor_after_set_query_uses_its_clamp_only_cursor() {
        let lines = ["foobar one", "nope", "foobar two"];
        let mut bar = FindBar::open_with("longerquery");
        bar.cursor_in_query = 2;

        // A query at least as long as the cursor leaves it where it
        // was: `set_query` only clamps, so the mid-query cursor is
        // preserved and further moves step from there.
        bar.set_query("foobar", &lines);
        assert_eq!(bar.cursor_in_query, 2);
        assert_eq!(bar.matches, vec![0, 2]);
        assert_eq!(bar.selected, Some(0));
        assert_eq!(bar.move_cursor_left(), 1);
        assert_eq!(bar.move_cursor_right(), 2);
        assert_eq!(bar.move_cursor_right(), 3);

        // A shorter query clamps the cursor to its end, and moves
        // from that clamped position behave as usual.
        bar.set_query("foo", &lines);
        assert_eq!(bar.cursor_in_query, 3);
        assert_eq!(bar.matches, vec![0, 2]);
        assert_eq!(bar.move_cursor_right(), 3);
        assert_eq!(bar.move_cursor_left(), 2);

        // None of the moves disturbed the search state.
        assert_eq!(bar.query, "foo");
        assert_eq!(bar.matches, vec![0, 2]);
        assert_eq!(bar.selected, Some(0));
    }

    #[test]
    fn reopen_last_with_history_applies_newest_query_and_opens() {
        let lines = ["alpha one", "beta one", "Alpha two", "beta two", "gamma"];
        let mut history = FindHistory::default();
        history.push("alpha");
        history.push("beta");

        let mut bar = FindBar::open_with("gamma");
        bar.set_query("gamma", &lines);
        assert_eq!(bar.selected_line(), Some(4));
        // Close first so the reopen of the bar is observable.
        bar.close();
        assert!(!bar.open);

        // `beta` is the newest entry, not the oldest (`alpha`).
        let returned = bar.reopen_last(&history, &lines);
        assert_eq!(returned, Some(1));
        assert!(bar.open);
        assert_eq!(bar.query, "beta");
        // Matches were recomputed case-insensitively against `lines`.
        assert_eq!(bar.matches, vec![1, 3]);
        assert_eq!(bar.selected, Some(0));
        assert_eq!(bar.selected_line(), Some(1));
        assert_eq!(bar.cursor_in_query, "beta".chars().count());
        assert_eq!(bar.status_text(), "1 of 2");
    }

    #[test]
    fn reopen_last_with_empty_history_only_opens_leaving_state_unchanged() {
        let lines = ["foo a", "bar", "foo b"];
        let history = FindHistory::default();

        let mut bar = FindBar::open_with("foo");
        bar.set_query("foo", &lines);
        assert_eq!(bar.next_match(), Some(2));
        // Mid-edit cursor and an off-first selection, so retaining
        // them is observable.
        bar.cursor_in_query = 1;
        let query_before = bar.query.clone();
        let matches_before = bar.matches.clone();
        let selected_before = bar.selected;

        // A different slice is handed in on purpose: the no-op must
        // not recompute anything against it.
        let returned = bar.reopen_last(&history, &["foo only line"]);
        assert_eq!(returned, Some(2));
        assert!(bar.open);
        assert_eq!(bar.query, query_before);
        assert_eq!(bar.cursor_in_query, 1);
        assert_eq!(bar.matches, matches_before);
        assert_eq!(bar.selected, selected_before);
        assert_eq!(bar.selected_line(), Some(2));
        assert_eq!(bar.status_text(), "2 of 2");
    }

    #[test]
    fn reopen_last_on_closed_bar_with_empty_history_opens_and_keeps_state() {
        let lines = ["foo a", "bar", "foo b"];
        let history = FindHistory::default();

        let mut bar = FindBar::open_with("foo");
        bar.set_query("foo", &lines);
        assert_eq!(bar.next_match(), Some(2));
        assert_eq!(bar.close(), Some(2));
        assert!(!bar.open);

        let returned = bar.reopen_last(&history, &lines);
        assert!(bar.open);
        assert_eq!(bar.query, "foo");
        assert_eq!(bar.matches, vec![0, 2]);
        assert_eq!(bar.selected_line(), Some(2));
        assert_eq!(returned, Some(2));
        assert_eq!(bar.status_text(), "2 of 2");
    }

    #[test]
    fn match_count_and_has_selection_track_set_query() {
        let lines = ["foo a", "bar", "foo b", "baz", "foo c"];
        let mut bar = FindBar::open_with("foo");
        // Opened but not searched yet: no matches and no selection.
        assert_eq!(bar.match_count(), 0);
        assert!(!bar.has_selection());

        bar.set_query("foo", &lines);
        assert_eq!(bar.match_count(), 3);
        assert!(bar.has_selection());

        // A search that matches nothing clears both reads.
        bar.set_query("zzz", &lines);
        assert_eq!(bar.match_count(), 0);
        assert!(!bar.has_selection());
    }

    #[test]
    fn match_count_and_has_selection_survive_next_match() {
        let lines = ["foo a", "bar", "foo b", "baz", "foo c"];
        let mut bar = FindBar::open_with("foo");
        bar.set_query("foo", &lines);
        assert_eq!(bar.match_count(), 3);
        assert!(bar.has_selection());

        // Stepping between matches changes neither the count nor the
        // presence of a selection, including across the wrap.
        assert_eq!(bar.next_match(), Some(2));
        assert_eq!(bar.match_count(), 3);
        assert!(bar.has_selection());
        assert_eq!(bar.next_match(), Some(4));
        assert_eq!(bar.next_match(), Some(0));
        assert_eq!(bar.match_count(), 3);
        assert!(bar.has_selection());
    }

    #[test]
    fn clear_resets_match_count_and_has_selection() {
        let lines = ["foo a", "bar", "foo b"];
        let mut bar = FindBar::open_with("foo");
        bar.set_query("foo", &lines);
        bar.next_match();
        assert_eq!(bar.match_count(), 2);
        assert!(bar.has_selection());

        bar.clear();
        assert_eq!(bar.match_count(), 0);
        assert!(!bar.has_selection());
    }

    #[test]
    fn empty_bar_has_no_matches_and_no_selection() {
        let bar = FindBar::default();
        assert_eq!(bar.match_count(), 0);
        assert!(!bar.has_selection());

        // An empty query never matches, even against non-empty lines.
        let mut bar = FindBar::open_with("");
        bar.set_query("", &["foo", "bar"]);
        assert_eq!(bar.match_count(), 0);
        assert!(!bar.has_selection());
    }

    #[test]
    fn match_count_and_has_selection_are_independent_reads() {
        // The two accessors read different fields, so a manually
        // assembled bar can make either true while the other is false.
        let mut bar = FindBar::default();
        bar.selected = Some(0);
        assert_eq!(bar.match_count(), 0);
        assert!(bar.has_selection());

        bar.selected = None;
        bar.matches = vec![0, 1];
        assert_eq!(bar.match_count(), 2);
        assert!(!bar.has_selection());
    }
}
