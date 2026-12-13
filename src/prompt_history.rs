//! Session prompt history — Up/Down recall for the prompt line.
//!
//! Pure model: no I/O, no clock, no global state. The caller owns the
//! prompt text; this type owns only what was submitted and where recall
//! currently sits inside it.
//!
//! Rules:
//!
//! * Blank submissions (empty or whitespace only) are ignored; surrounding
//!   whitespace is trimmed from what is stored.
//! * A submission identical to the newest entry is collapsed — history
//!   never gains two of the same entry in a row.
//! * Any non-blank submission ends recall: the cursor and the stashed
//!   draft are cleared, so the next Up starts at the newest entry and
//!   stashes the then-current draft.
//! * The first Up stashes the in-progress draft verbatim. Walking Down
//!   past the newest entry restores that stash and clears the cursor.
//! * Up at the oldest entry stays there. Up with no history returns the
//!   draft unchanged and stashes nothing.

/// Submitted prompts, oldest first, plus the recall cursor into them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PromptHistory {
    entries: Vec<String>,
    draft_stash: Option<String>,
    cursor: Option<usize>,
}

impl PromptHistory {
    /// An empty history: no entries and no recall in progress.
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            draft_stash: None,
            cursor: None,
        }
    }

    /// Record a submitted prompt.
    ///
    /// Blank text is ignored entirely. A duplicate of the newest entry
    /// is not stored again. Either way, a non-blank submission resets
    /// recall, so the next [`up`](Self::up) starts at the newest entry.
    pub fn submit(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if self.entries.last().map(String::as_str) != Some(text) {
            self.entries.push(text.to_owned());
        }
        self.cursor = None;
        self.draft_stash = None;
    }

    /// Recall the next older entry for the prompt line.
    ///
    /// The first call stashes `current_draft` verbatim and returns the
    /// newest entry; later calls ignore `current_draft` and walk older,
    /// staying at the oldest entry. With no history, the draft comes
    /// back unchanged.
    pub fn up(&mut self, current_draft: &str) -> String {
        if self.entries.is_empty() {
            return current_draft.to_owned();
        }
        let index = match self.cursor {
            None => {
                self.draft_stash = Some(current_draft.to_owned());
                self.entries.len() - 1
            }
            Some(0) => 0,
            Some(index) => index - 1,
        };
        self.cursor = Some(index);
        self.entries[index].clone()
    }

    /// Recall the next newer entry for the prompt line.
    ///
    /// Walking past the newest entry restores the draft stashed by the
    /// first [`up`](Self::up) and clears the cursor. With no recall in
    /// progress this returns an empty string and changes nothing, so
    /// callers apply the result only while recalling.
    pub fn down(&mut self) -> String {
        match self.cursor {
            None => String::new(),
            Some(index) if index + 1 < self.entries.len() => {
                self.cursor = Some(index + 1);
                self.entries[index + 1].clone()
            }
            Some(_) => {
                self.cursor = None;
                self.draft_stash.take().unwrap_or_default()
            }
        }
    }

    /// The submitted prompts, oldest first.
    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    /// Find entries containing `needle`, case-insensitively.
    ///
    /// Returns `(index, entry)` pairs in storage order (oldest first).
    /// A blank needle matches nothing.
    pub fn search_history(&self, needle: &str) -> Vec<(usize, &str)> {
        let needle = needle.trim();
        if needle.is_empty() {
            return Vec::new();
        }
        let needle = needle.to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.to_lowercase().contains(&needle))
            .map(|(index, entry)| (index, entry.as_str()))
            .collect()
    }

    /// Render the history as numbered lines, oldest first.
    ///
    /// Each line is `1. <entry>`, `2. <entry>`, and so on, joined by
    /// newlines with no trailing newline. An empty history renders as
    /// `no history`.
    pub fn render_history_text(&self) -> String {
        if self.entries.is_empty() {
            return "no history".to_owned();
        }
        self.entries
            .iter()
            .enumerate()
            .map(|(index, entry)| format!("{}. {}", index + 1, entry))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_history_text_empty() {
        let history = PromptHistory::new();
        assert_eq!(history.render_history_text(), "no history");
    }

    #[test]
    fn render_history_text_single() {
        let mut history = PromptHistory::new();
        history.submit("only prompt");
        assert_eq!(history.render_history_text(), "1. only prompt");
    }

    #[test]
    fn render_history_text_populated() {
        let mut history = PromptHistory::new();
        history.submit("first");
        history.submit("second");
        history.submit("third");
        assert_eq!(
            history.render_history_text(),
            "1. first\n2. second\n3. third"
        );
    }

    #[test]
    fn search_history_mixed() {
        let mut history = PromptHistory::new();
        history.submit("first alpha prompt");
        history.submit("second beta");
        history.submit("third alpha again");
        history.submit("last gamma");
        assert_eq!(
            history.search_history("alpha"),
            vec![(0, "first alpha prompt"), (2, "third alpha again")]
        );
    }

    #[test]
    fn search_history_case_insensitive() {
        let mut history = PromptHistory::new();
        history.submit("Hello World");
        history.submit("goodbye");
        history.submit("HELLO again");
        assert_eq!(
            history.search_history("hello"),
            vec![(0, "Hello World"), (2, "HELLO again")]
        );
        assert_eq!(history.search_history("WORLD"), vec![(0, "Hello World")]);
    }

    #[test]
    fn search_history_blank_needle() {
        let mut history = PromptHistory::new();
        history.submit("something");
        assert!(history.search_history("   \t ").is_empty());
    }

    #[test]
    fn search_history_empty_needle_and_empty_history() {
        let mut history = PromptHistory::new();
        assert!(history.search_history("anything").is_empty());
        history.submit("something");
        assert!(history.search_history("").is_empty());
    }
}
