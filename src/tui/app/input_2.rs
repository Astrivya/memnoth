impl App {
    /// Insert the highlighted mention, preserving the text on both sides of
    /// the `@` and leaving the cursor just past the inserted token.
    pub fn accept_mention(&mut self) -> Option<String> {
        if !self.mentions.is_open() {
            return None;
        }
        let row = self
            .mentions
            .rows
            .get(self.mentions.selected_index())?
            .clone();
        if !row.enabled {
            return None;
        }
        let (start, end) = (self.mentions.start, self.mentions.end);
        let chars: Vec<char> = self.input.chars().collect();
        if start > end || end > chars.len() {
            return None;
        }
        let mut next: String = chars[..start].iter().collect();
        next.push_str(&row.token);
        next.extend(chars[end..].iter());
        self.input = next;
        self.cursor = start + row.token.chars().count();
        self.mentions.suppressed = Some(self.mentions.prefix.clone());
        self.mentions.close();
        self.sync_completion_flags();
        Some(row.token)
    }

    /// Re-derive the `/` dropdown and the `@` picker from the line being edited.
    ///
    /// Both are functions of the prompt, not separate modes: every edit
    /// recomputes them, so no state can disagree with what is on screen.
    pub fn sync_slash(&mut self) {
        let root = if self.completion.workspace_root.as_os_str().is_empty() {
            std::env::current_dir().unwrap_or_default()
        } else {
            self.completion.workspace_root.clone()
        };
        // Path-argument completion follows the session root (which `/cd`
        // moves), not the process cwd it launched from.
        self.slash.set_workspace_root(&root);
        self.slash.sync(&self.input, self.cursor);
        self.sync_mentions(&root);
    }
}
