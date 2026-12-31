/// Whether a finished frame must have every colour stripped.
///
/// Two signals arm the strip, and either is enough: the app theme says
/// no-colour (the environment guard at startup, or a palette choice synced
/// through [`Palette::theme`]), or the active palette itself is the
/// no-colour one. The second arm is what makes a picker-chosen `NoColor`
/// arm the strip even while it is only being previewed, before Enter has
/// synced `app.theme`.
pub fn strip_armed(app_theme: Theme, active: Palette) -> bool {
    app_theme == Theme::NoColor || active == Palette::NoColor
}
impl Palette {
    /// Every selectable palette, in registry order.
    pub fn all() -> &'static [Palette] {
        &PALETTE_ORDER
    }

    /// Stable id for config, `MEMNOTH_PALETTE` and the picker.
    pub fn id(self) -> &'static str {
        PALETTES[palette_index(self) as usize].id
    }

    /// Human-readable name for picker rows; the stable key is still [`Self::id`].
    pub fn label(self) -> &'static str {
        PALETTE_LABELS[palette_index(self) as usize]
    }

    /// Inverse of [`Palette::id`], with a few compatibility aliases and the
    /// picker labels (space/hyphen insensitive) so a label copied from the
    /// picker also works with `/theme` and config values.
    pub fn parse_id(s: &str) -> Option<Palette> {
        let normalized = s.trim().to_ascii_lowercase();
        let as_words = normalized.replace(['-', '_'], " ");
        let collapsed = as_words.split_whitespace().collect::<Vec<_>>().join(" ");
        for (idx, def) in PALETTES.iter().enumerate() {
            let label = PALETTE_LABELS[idx].to_ascii_lowercase();
            if def.id == normalized.as_str() || (!collapsed.is_empty() && label == collapsed) {
                return PALETTE_ORDER.get(idx).copied();
            }
        }
        match normalized.as_str() {
            "light" => Some(Self::Cream),
            "default" => Some(Self::GithubDarkDimmed),
            "contrast" => Some(Self::HighContrast),
            _ => None,
        }
    }

    /// Resolve from the existing theme plus the optional palette override.
    /// `MEMNOTH_PALETTE` accepts any [`Palette::id`] (plus the `light`,
    /// `default` and `contrast` aliases). `Theme::NoColor` and
    /// `Theme::HighContrast` always win (accessibility gate).
    pub fn from_env(theme: Theme) -> Self {
        if theme == Theme::NoColor {
            return Self::NoColor;
        }
        if theme == Theme::HighContrast {
            return Self::HighContrast;
        }
        std::env::var("MEMNOTH_PALETTE")
            .ok()
            .as_deref()
            .and_then(Self::parse_id)
            .unwrap_or(Self::GithubDarkDimmed)
    }

    /// The app-level [`Theme`] this palette derives.
    ///
    /// `app.theme` is the state the frame-wide colour strip gates on, so a
    /// palette chosen in the picker must derive its theme here rather than
    /// leaving the strip armed (or disarmed) by whatever theme was active at
    /// startup. Only the two accessibility palettes map to a non-default
    /// theme; every other palette is the default theme with different tokens.
    pub fn theme(self) -> Theme {
        match self {
            Self::NoColor => Theme::NoColor,
            Self::HighContrast => Theme::HighContrast,
            _ => Theme::Default,
        }
    }
}
impl Tokens {
    pub fn for_palette(palette: Palette) -> Self {
        let all = HARMONIZED_PALETTES
            .get_or_init(|| std::array::from_fn(|index| PALETTES[index].tokens.harmonized()));
        all[palette_index(palette) as usize]
    }

    /// The same palette, with every role lifted until it is readable on both
    /// surfaces it can appear on.
    ///
    /// A theme keeps its hues; only lightness moves, and only where a measured
    /// ratio was short. That is what makes "composer colours match the theme"
    /// true for all nineteen themes rather than for the three that were checked
    /// by eye.
    pub fn harmonized(self) -> Self {
        if !self.colored() {
            return self;
        }
        // Every dark palette paints its page on true black, with one raised
        // light-black surface so user-turn bands and panels stay visible.
        // Light palettes keep their own paper tones.
        let dark_black = matches!(
            self.canvas,
            Color::Rgb(..) if luminance(self.canvas).unwrap_or(1.0) < 0.5
        );
        let canvas = if dark_black { DARK_CANVAS } else { self.canvas };
        let surface = if dark_black {
            DARK_SURFACE
        } else {
            self.surface
        };
        // A dark canvas needs lighter ink; a light canvas needs darker ink.
        let toward = if luminance(canvas).unwrap_or(0.0) < 0.5 {
            Color::Rgb(255, 255, 255)
        } else {
            Color::Rgb(0, 0, 0)
        };
        let ink = |color: Color, ratio: f64| {
            let color = lift(color, canvas, toward, ratio);
            lift(color, surface, toward, ratio)
        };
        let selection = readable_pair(self.selected_fg, self.selected_bg, 4.5);
        Self {
            canvas,
            surface,
            // Body text carries the reading load, so it gets AAA rather than AA.
            text: ink(self.text, 7.0),
            muted: ink(self.muted, 3.0),
            border: lift(self.border, surface, toward, 1.6),
            accent: ink(self.accent, 3.0),
            success: ink(self.success, 3.0),
            warning: ink(self.warning, 3.0),
            error: ink(self.error, 3.0),
            // A selection can be a light chip on a dark canvas (Solarized does
            // exactly that), so the pair is fixed as a pair.
            selected_fg: selection.0,
            selected_bg: selection.1,
        }
    }

    /// Whether these tokens carry any colour at all.
    pub fn colored(&self) -> bool {
        self.text != Color::Reset
    }
}
fn palette_index(p: Palette) -> u8 {
    PALETTE_ORDER
        .iter()
        .position(|&candidate| candidate == p)
        .expect("every Palette variant is in PALETTE_ORDER") as u8
}
/// Set the process-wide palette. Called at startup and on `/set-theme` so every
/// surface shares one audited set of tokens. Calling it again simply replaces
/// the previous choice; there is no one-shot initialisation to fight.
pub fn init_palette(palette: Palette) {
    let index = palette_index(palette);
    #[cfg(not(test))]
    ACTIVE_PALETTE.store(index, std::sync::atomic::Ordering::Release);
    #[cfg(test)]
    ACTIVE_PALETTE.with(|slot| slot.set(index));
}
/// The current palette. Defaults from the environment until first set.
pub fn palette() -> Palette {
    #[cfg(not(test))]
    let idx = ACTIVE_PALETTE.load(std::sync::atomic::Ordering::Acquire) as usize;
    #[cfg(test)]
    let idx = ACTIVE_PALETTE.with(|slot| slot.get()) as usize;
    PALETTE_ORDER
        .get(idx)
        .copied()
        .unwrap_or_else(|| Palette::from_env(Theme::Default))
}
/// The current semantic tokens, following `/set-theme` changes.
pub fn tokens() -> Tokens {
    Tokens::for_palette(palette())
}
impl ScreenReaderOutput {
    /// Format an entry for plain text output (screen reader mode)
    pub fn format_entry(entry: &crate::tui::app::Entry) -> String {
        let role_str = match entry.role {
            crate::tui::app::EntryRole::User => "[USER]",
            crate::tui::app::EntryRole::Answer => "[ASSISTANT]",
            crate::tui::app::EntryRole::Info => "[INFO]",
            crate::tui::app::EntryRole::Error => "[ERROR]",
            crate::tui::app::EntryRole::Tool => "[TOOL]",
            crate::tui::app::EntryRole::ToolDone => "[TOOL]",
            crate::tui::app::EntryRole::ToolFailed => "[TOOL FAILED]",
            crate::tui::app::EntryRole::ToolInterrupted => "[TOOL INTERRUPTED]",
            crate::tui::app::EntryRole::Thinking => "[THINKING]",
            crate::tui::app::EntryRole::Agent => "[AGENT]",
            crate::tui::app::EntryRole::Compaction => "[COMPACTION]",
        };
        format!("{} {}", role_str, entry.text)
    }

    /// Format a transcript for plain text output
    pub fn format_transcript(entries: &[crate::tui::app::Entry]) -> String {
        entries
            .iter()
            .map(Self::format_entry)
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// Format help text for plain text output
    pub fn format_help() -> String {
        r#"memnoth session — commands

/help                      this list
/quit                      leave (also :q, ctrl-c)
/clear                     clear the transcript
/home                      the brief: what is here, what is missing
/new [name]                start a fresh conversation in this window
/sessions                  every conversation, with a preview (alias: /resume)
/models                    browse, search and switch models (alias: /model)
/search                    open search overlay
/search <query>            ask the vault and the graph (no model)
/context                   open context overlay
/diff                      open diff overlay
/rewind                    open rewind overlay
/permissions               open permissions overlay
/doctor                    paths, vault, graph, model, MCP, profiles
/vault init                create the vault
/vault status              what the vault holds
/vault sync [--project ID | --team ID] [--dry-run] sync local beliefs with the console /vault or team projection (plaintext, not the encrypted snapshot)
/vault asof [--at WHEN] [--name N]   what was believed at an instant
/vault history <name>      every version, with the reason it changed
/vault contradictions [name]         beliefs explicitly contradicted
/vault remember <name> [--kind K] <fact…>   record a fact
/vault recall <query>      search the vault
/kg index [--full] [--no-embed]      build or update the code graph
/kg status                 what was built, when, and from where
/kg impact <symbol>        definitions, references, tests
/kg search <query>         find symbols by name
/mcp doctor                what clients are registered, and where
/teams join <code>         accept an invite and join an organization
/init                      generate AGENTS.md
/memory                    edit project memory
!<cmd>                     shell passthrough (sandbox policy applies)

Keys: enter send ? shift+enter newline · ↑↓ history · ←→ edit · pgup/pgdn scroll · end newest · ctrl-c copy/cancel/quit"#
            .to_string()
    }

    /// Format keybindings for plain text output
    pub fn format_keybindings() -> String {
        r#"Global keybindings:
  Enter                Send message
  Shift+Enter          New line
  ?/?                  History navigation
  ?/?                  Edit cursor movement
  Home/End             Line start/end (empty prompt: top/bottom)
  PgUp/PgDn            Scroll transcript
  Esc                  Clear the input line
  Ctrl+C               Copy selection, else cancel / clear / quit
  Ctrl+D               Quit
  Shift+arrows/Home/End  Select draft text
  Ctrl+Shift+A         Select all draft text
  Ctrl+Shift+C / Ctrl+Insert  Copy selected draft text
  Ctrl+X / Shift+Delete  Cut selection
  Ctrl+Shift+V / Shift+Insert  Paste clipboard text
  Ctrl+Z / Ctrl+Y      Undo / redo

Overlay keybindings:
  Tab / Shift+Tab    Switch tabs
  ↑/↓                Navigate entries
  Enter              View detail / Select
  Esc                Close overlay / Back from detail
  Ctrl+C             Copy entry
  P                  Pin entry
  R                  Refresh

Diff overlay:
  a / r              Accept / Reject current hunk
  A / R              Accept / Reject all hunks
  n / N              Next / Previous conflict
  s                  Toggle side-by-side view
  w                  Toggle whitespace
  l                  Toggle line numbers
  ?                  Show help

Rewind overlay:
  Enter              Resume session / View detail
  B                  Branch from turn
  D                  Delete session

Context overlay:
  Ctrl+X             Compact context

Tasks overlay:
  Ctrl+R             Retry failed task
  Ctrl+X             Cancel running task
  Ctrl+C             Clear completed tasks
  A                  Toggle auto-refresh"#
            .to_string()
    }
}
