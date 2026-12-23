//! Theme system for accessibility: high contrast, no color, etc.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, Clear};

use crate::mode::{Autonomy, Mode};
use crate::tui::app::Theme;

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

/// [`theme_for`] against this process's environment.
pub fn theme_from_env() -> Option<Theme> {
    theme_for(
        std::env::var_os("NO_COLOR")
            .map(|value| value.to_string_lossy().into_owned())
            .as_deref(),
        std::env::var("TERM").ok().as_deref(),
    )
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

// ── Semantic token palette ────────────────────────────────────────────────
//
// Implementation of docs/research/cli-theme-and-design-2026-11-23.md. These
// are *semantic roles*, not decoration: one accent, meaning-only, with
// audited contrast in both modes. Render code must reference `tokens()`
// rather than picking raw colours, so a theme change cannot drift across
// surfaces. Values are the Radix Sand + Orange scale with the Rosé Pine Dawn
// cream canvas; all pairs clear WCAG AA (>= 4.5:1 text, >= 3:1 borders).

/// The palette family selected for this process.
///
/// These are the stable variants other modules name directly (`Palette::Dark`,
/// `Palette::NoColor`, …). The colours themselves live in the [`PALETTES`]
/// registry, so adding a theme is one table row rather than another match arm
/// in every renderer. `Palette::all()` walks every selectable theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Palette {
    /// Radix Sand + Orange on Rosé Pine Dawn cream (light mode).
    Cream,
    /// Radix Sand + Orange on near-black, the classic dark mode.
    Dark,
    /// Catppuccin Mocha, the warm dark flavour.
    CatppuccinMocha,
    /// Catppuccin Latte, the warm light flavour.
    CatppuccinLatte,
    /// Nord, a cool desaturated dark theme.
    Nord,
    /// Everforest, a low-contrast green dark theme.
    Everforest,
    /// Tokyo Night, a cool blue-violet dark theme.
    TokyoNight,
    /// Gruvbox, a warm retro dark theme.
    Gruvbox,
    /// Rosé Pine Dawn, a soft warm light theme for long reading.
    RosePineDawn,
    /// Rosé Pine Moon, a muted twilight dark theme.
    RosePineMoon,
    /// Solarized Light, the low-glare daylight scheme.
    SolarizedLight,
    /// Solarized Dark, the precision dark scheme.
    SolarizedDark,
    /// Kanagawa, an ink-wash dark theme.
    Kanagawa,
    /// Ayu Mirage, a gold-on-blue-gray agent theme.
    AyuMirage,
    /// Flexoki Light, warm paper for reading and writing.
    FlexokiLight,
    /// Flexoki Dark, warm ink for low-light reading and writing.
    FlexokiDark,
    /// GitHub Dark Dimmed, a restrained palette for dense diffs and logs.
    /// The default until someone picks another one.
    GithubDarkDimmed,
    /// Maximal contrast; keeps meaning but removes subtlety.
    HighContrast,
    /// No colour at all; modifiers and glyphs still carry meaning.
    NoColor,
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

/// Resolve the startup palette from a stored `[ui] theme` value.
///
/// This is the one precedence order shared by the session TUI and the
/// standalone `mn connect` screens: a terminal accessibility request
/// (`NO_COLOR`/`TERM=dumb`) wins; otherwise a stored palette id (or legacy
/// theme name) wins; otherwise `MEMNOTH_PALETTE`, then the default palette.
pub fn startup_palette(stored_theme: Option<&str>) -> Palette {
    if theme_from_env().is_some() {
        return Palette::NoColor;
    }
    stored_theme
        .and_then(Palette::parse_id)
        .unwrap_or_else(|| Palette::from_env(Theme::Default))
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

/// Audited semantic colours for one palette. Ratios are in the research doc.
///
/// The TUI spends these roles as follows; a renderer that reaches for a raw
/// `Color::` is a palette switch that will look wrong on some other theme.
///
/// | Token | Where it is allowed |
/// |---|---|
/// | `canvas` | terminal/page background; never used as a text colour |
/// | `surface` | overlays, cards, rails and the prompt box |
/// | `text` | answers, file names, values, primary labels |
/// | `muted` | metadata, timestamps, captions, reasoning, placeholders |
/// | `border` | panel edges, rules, dividers, unfilled meters |
/// | `accent` | focus, user prompt, live tool, links, titles, active tab |
/// | `success` | completed work, checks, diff additions |
/// | `warning` | pending work, attention, plan mode, diff pending |
/// | `error` | failed work, destructive state, diff removals |
/// | `selected_bg` / `selected_fg` | selection fill and its readable ink only |
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tokens {
    pub canvas: Color,
    pub surface: Color,
    pub text: Color,
    pub muted: Color,
    pub border: Color,
    pub accent: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub selected_bg: Color,
    pub selected_fg: Color,
}

/// One row in the theme registry: a stable id and its audited tokens.
#[derive(Debug, Clone, Copy)]
struct PaletteDef {
    id: &'static str,
    tokens: Tokens,
}

/// The registry. Its index is exactly the `u8` held in `ACTIVE_PALETTE`, so a
/// live `/set-theme` switch is visible on the next draw with no OnceLock.
static PALETTES: [PaletteDef; 19] = [
    PaletteDef {
        id: "cream",
        tokens: Tokens {
            canvas: Color::Rgb(250, 244, 237),      // #faf4ed
            surface: Color::Rgb(253, 253, 252),     // #fdfdfc
            text: Color::Rgb(33, 32, 28),           // #21201c
            muted: Color::Rgb(99, 99, 94),          // #63635e
            border: Color::Rgb(157, 156, 150),      // #9d9c96
            accent: Color::Rgb(184, 67, 0),         // #b84300
            success: Color::Rgb(33, 131, 88),       // #218358
            warning: Color::Rgb(154, 103, 0),       // #9a6700
            error: Color::Rgb(206, 44, 49),         // #ce2c31
            selected_bg: Color::Rgb(184, 67, 0),    // #b84300
            selected_fg: Color::Rgb(255, 253, 252), // #fffdfc
        },
    },
    PaletteDef {
        id: "dark",
        tokens: Tokens {
            canvas: Color::Rgb(17, 17, 16),        // #111110
            surface: Color::Rgb(28, 28, 26),       // #1c1c1a
            text: Color::Rgb(238, 238, 236),       // #eeeeec
            muted: Color::Rgb(181, 179, 173),      // #b5b3ad
            border: Color::Rgb(90, 89, 84),        // #5a5954
            accent: Color::Rgb(255, 160, 87),      // #ffa057
            success: Color::Rgb(61, 214, 140),     // #3dd68c
            warning: Color::Rgb(235, 193, 119),    // #ebc177
            error: Color::Rgb(255, 149, 146),      // #ff9592
            selected_bg: Color::Rgb(255, 160, 87), // #ffa057
            selected_fg: Color::Rgb(17, 17, 16),   // #111110
        },
    },
    PaletteDef {
        id: "catppuccin-mocha",
        tokens: Tokens {
            canvas: Color::Rgb(30, 30, 46),         // #1e1e2e
            surface: Color::Rgb(24, 24, 37),        // #181825
            text: Color::Rgb(205, 214, 244),        // #cdd6f4
            muted: Color::Rgb(166, 173, 200),       // #a6adc8
            border: Color::Rgb(88, 91, 112),        // #585b70
            accent: Color::Rgb(137, 180, 250),      // #89b4fa
            success: Color::Rgb(166, 227, 161),     // #a6e3a1
            warning: Color::Rgb(249, 226, 175),     // #f9e2af
            error: Color::Rgb(243, 139, 168),       // #f38ba8
            selected_bg: Color::Rgb(203, 166, 247), // #cba6f7
            selected_fg: Color::Rgb(30, 30, 46),    // #1e1e2e
        },
    },
    PaletteDef {
        id: "catppuccin-latte",
        tokens: Tokens {
            canvas: Color::Rgb(239, 241, 245),      // #eff1f5
            surface: Color::Rgb(230, 233, 239),     // #e6e9ef
            text: Color::Rgb(76, 79, 105),          // #4c4f69
            muted: Color::Rgb(108, 111, 133),       // #6c6f85
            border: Color::Rgb(172, 176, 190),      // #acb0be
            accent: Color::Rgb(30, 102, 245),       // #1e66f5
            success: Color::Rgb(64, 160, 43),       // #40a02b
            warning: Color::Rgb(223, 142, 29),      // #df8e1d
            error: Color::Rgb(210, 15, 57),         // #d20f39
            selected_bg: Color::Rgb(136, 57, 239),  // #8839ef
            selected_fg: Color::Rgb(239, 241, 245), // #eff1f5
        },
    },
    PaletteDef {
        id: "nord",
        tokens: Tokens {
            canvas: Color::Rgb(46, 52, 64),         // #2e3440
            surface: Color::Rgb(59, 66, 82),        // #3b4252
            text: Color::Rgb(216, 222, 233),        // #d8dee9
            muted: Color::Rgb(139, 149, 167),       // #8b95a7 readable muted
            border: Color::Rgb(94, 106, 130),       // #5e6a82 border
            accent: Color::Rgb(136, 192, 208),      // #88c0d0
            success: Color::Rgb(163, 190, 140),     // #a3be8c
            warning: Color::Rgb(235, 203, 139),     // #ebcb8b
            error: Color::Rgb(191, 97, 106),        // #bf616a
            selected_bg: Color::Rgb(136, 192, 208), // #88c0d0
            selected_fg: Color::Rgb(46, 52, 64),    // #2e3440
        },
    },
    PaletteDef {
        id: "everforest",
        tokens: Tokens {
            canvas: Color::Rgb(45, 53, 59),         // #2d353b
            surface: Color::Rgb(52, 63, 68),        // #343f44
            text: Color::Rgb(211, 198, 170),        // #d3c6aa
            muted: Color::Rgb(133, 146, 137),       // #859289
            border: Color::Rgb(85, 99, 90),         // #55635a border
            accent: Color::Rgb(167, 192, 128),      // #a7c080
            success: Color::Rgb(131, 192, 146),     // #83c092
            warning: Color::Rgb(219, 188, 127),     // #dbbc7f
            error: Color::Rgb(230, 126, 128),       // #e67e80
            selected_bg: Color::Rgb(167, 192, 128), // #a7c080
            selected_fg: Color::Rgb(45, 53, 59),    // #2d353b
        },
    },
    PaletteDef {
        id: "tokyo-night",
        tokens: Tokens {
            canvas: Color::Rgb(26, 27, 38),         // #1a1b26
            surface: Color::Rgb(36, 40, 59),        // #24283b
            text: Color::Rgb(192, 202, 245),        // #c0caf5
            muted: Color::Rgb(122, 130, 168),       // #7a82a8 readable muted
            border: Color::Rgb(79, 87, 130),        // #4f5782 border
            accent: Color::Rgb(122, 162, 247),      // #7aa2f7
            success: Color::Rgb(158, 206, 106),     // #9ece6a
            warning: Color::Rgb(224, 175, 104),     // #e0af68
            error: Color::Rgb(247, 118, 142),       // #f7768e
            selected_bg: Color::Rgb(122, 162, 247), // #7aa2f7
            selected_fg: Color::Rgb(26, 27, 38),    // #1a1b26
        },
    },
    PaletteDef {
        id: "gruvbox",
        tokens: Tokens {
            canvas: Color::Rgb(40, 40, 40),        // #282828
            surface: Color::Rgb(50, 48, 47),       // #32302f
            text: Color::Rgb(235, 219, 178),       // #ebdbb2
            muted: Color::Rgb(168, 153, 132),      // #a89984
            border: Color::Rgb(102, 92, 84),       // #665c54 border
            accent: Color::Rgb(254, 128, 25),      // #fe8019
            success: Color::Rgb(184, 187, 38),     // #b8bb26
            warning: Color::Rgb(250, 189, 47),     // #fabd2f
            error: Color::Rgb(251, 73, 52),        // #fb4934
            selected_bg: Color::Rgb(254, 128, 25), // #fe8019
            selected_fg: Color::Rgb(40, 40, 40),   // #282828
        },
    },
    PaletteDef {
        id: "rose-pine-dawn",
        tokens: Tokens {
            canvas: Color::Rgb(250, 244, 237),      // #faf4ed base
            surface: Color::Rgb(255, 250, 243),     // #fffaf3 surface
            text: Color::Rgb(87, 82, 121),          // #575279 text
            muted: Color::Rgb(111, 106, 138),       // #6f6a8a subtle ink
            border: Color::Rgb(142, 135, 158),      // #8e879e border
            accent: Color::Rgb(40, 105, 131),       // #286983 pine
            success: Color::Rgb(58, 112, 95),       // #3a705f leaf
            warning: Color::Rgb(138, 95, 0),        // #8a5f00 gold ink
            error: Color::Rgb(169, 79, 103),        // #a94f67 love ink
            selected_bg: Color::Rgb(40, 105, 131),  // #286983 pine
            selected_fg: Color::Rgb(255, 250, 243), // #fffaf3
        },
    },
    PaletteDef {
        id: "rose-pine-moon",
        tokens: Tokens {
            canvas: Color::Rgb(35, 33, 54),         // #232136 base
            surface: Color::Rgb(42, 39, 63),        // #2a273f surface
            text: Color::Rgb(224, 222, 244),        // #e0def4 text
            muted: Color::Rgb(144, 140, 170),       // #908caa subtle
            border: Color::Rgb(115, 115, 143),      // #73738f border
            accent: Color::Rgb(196, 167, 231),      // #c4a7e7 iris
            success: Color::Rgb(156, 207, 216),     // #9ccfd8 foam
            warning: Color::Rgb(246, 193, 119),     // #f6c177 gold
            error: Color::Rgb(235, 111, 146),       // #eb6f92 love
            selected_bg: Color::Rgb(196, 167, 231), // #c4a7e7 iris
            selected_fg: Color::Rgb(35, 33, 54),    // #232136
        },
    },
    PaletteDef {
        id: "solarized-light",
        tokens: Tokens {
            canvas: Color::Rgb(253, 246, 227),      // #fdf6e3 base3
            surface: Color::Rgb(238, 232, 213),     // #eee8d5 base2
            text: Color::Rgb(88, 110, 117),         // #586e75 base01
            muted: Color::Rgb(95, 116, 123),        // #5f747b quiet ink
            border: Color::Rgb(127, 144, 146),      // #7f9092 border
            accent: Color::Rgb(31, 111, 159),       // #1f6f9f readable blue
            success: Color::Rgb(95, 116, 0),        // #5f7400 green ink
            warning: Color::Rgb(138, 95, 0),        // #8a5f00 yellow ink
            error: Color::Rgb(194, 47, 44),         // #c22f2c red ink
            selected_bg: Color::Rgb(31, 111, 159),  // #1f6f9f
            selected_fg: Color::Rgb(253, 246, 227), // #fdf6e3
        },
    },
    PaletteDef {
        id: "solarized-dark",
        tokens: Tokens {
            canvas: Color::Rgb(0, 43, 54),         // #002b36 base03
            surface: Color::Rgb(7, 54, 66),        // #073642 base02
            text: Color::Rgb(147, 161, 161),       // #93a1a1 base1
            muted: Color::Rgb(122, 149, 153),      // #7a9599 quiet content
            border: Color::Rgb(58, 127, 141),      // #3a7f8d border
            accent: Color::Rgb(63, 159, 232),      // #3f9fe8 readable blue
            success: Color::Rgb(133, 153, 0),      // #859900 green
            warning: Color::Rgb(181, 137, 0),      // #b58900 yellow
            error: Color::Rgb(232, 107, 95),       // #e86b5f readable red
            selected_bg: Color::Rgb(38, 139, 210), // #268bd2 blue
            selected_fg: Color::Rgb(0, 43, 54),    // #002b36
        },
    },
    PaletteDef {
        id: "kanagawa",
        tokens: Tokens {
            canvas: Color::Rgb(31, 31, 40),         // #1f1f28 sumiInk3
            surface: Color::Rgb(42, 42, 55),        // #2a2a37 sumiInk4
            text: Color::Rgb(220, 215, 186),        // #dcd7ba fujiWhite
            muted: Color::Rgb(166, 166, 156),       // #a6a69c dragonGray
            border: Color::Rgb(107, 107, 133),      // #6b6b85 border
            accent: Color::Rgb(126, 156, 216),      // #7e9cd8 crystalBlue
            success: Color::Rgb(152, 187, 108),     // #98bb6c springGreen
            warning: Color::Rgb(230, 195, 132),     // #e6c384 carpYellow
            error: Color::Rgb(228, 104, 118),       // #e46876 waveRed
            selected_bg: Color::Rgb(126, 156, 216), // #7e9cd8 crystalBlue
            selected_fg: Color::Rgb(31, 31, 40),    // #1f1f28
        },
    },
    PaletteDef {
        id: "ayu-mirage",
        tokens: Tokens {
            canvas: Color::Rgb(31, 36, 48),         // #1f2430 background
            surface: Color::Rgb(40, 46, 59),        // #282e3b panel
            text: Color::Rgb(204, 202, 194),        // #cccac2 text
            muted: Color::Rgb(154, 154, 152),       // #9a9a98 muted
            border: Color::Rgb(82, 96, 113),        // #526071 border
            accent: Color::Rgb(255, 204, 102),      // #ffcc66 accent
            success: Color::Rgb(166, 204, 112),     // #a6cc70 green
            warning: Color::Rgb(255, 143, 64),      // #ff8f40 orange, distinct from accent
            error: Color::Rgb(242, 135, 121),       // #f28779 red
            selected_bg: Color::Rgb(255, 204, 102), // #ffcc66 accent
            selected_fg: Color::Rgb(31, 36, 48),    // #1f2430
        },
    },
    PaletteDef {
        id: "flexoki-light",
        tokens: Tokens {
            canvas: Color::Rgb(255, 252, 240),      // #fffcf0 paper
            surface: Color::Rgb(242, 240, 229),     // #f2f0e5 base-50
            text: Color::Rgb(16, 15, 15),           // #100f0f black
            muted: Color::Rgb(111, 110, 105),       // #6f6e69 base-600
            border: Color::Rgb(183, 181, 172),      // #b7b5ac base-300
            accent: Color::Rgb(32, 94, 166),        // #205ea6 blue-600
            success: Color::Rgb(102, 128, 11),      // #66800b green-600
            warning: Color::Rgb(188, 82, 21),       // #bc5215 orange-600
            error: Color::Rgb(175, 48, 41),         // #af3029 red-600
            selected_bg: Color::Rgb(32, 94, 166),   // #205ea6 blue-600
            selected_fg: Color::Rgb(255, 252, 240), // #fffcf0 paper
        },
    },
    PaletteDef {
        id: "flexoki-dark",
        tokens: Tokens {
            canvas: Color::Rgb(16, 15, 15),        // #100f0f black
            surface: Color::Rgb(28, 27, 26),       // #1c1b1a base-950
            text: Color::Rgb(206, 205, 195),       // #cecdc3 base-200
            muted: Color::Rgb(135, 133, 128),      // #878580 base-500
            border: Color::Rgb(87, 86, 83),        // #575653 base-700
            accent: Color::Rgb(67, 133, 190),      // #4385be blue-400
            success: Color::Rgb(135, 154, 57),     // #879a39 green-400
            warning: Color::Rgb(208, 162, 21),     // #d0a215 yellow-400
            error: Color::Rgb(209, 77, 65),        // #d14d41 red-400
            selected_bg: Color::Rgb(67, 133, 190), // #4385be blue-400
            selected_fg: Color::Rgb(16, 15, 15),   // #100f0f black
        },
    },
    PaletteDef {
        id: "github-dark-dimmed",
        tokens: Tokens {
            canvas: Color::Rgb(34, 39, 46),        // #22272e canvas.default
            surface: Color::Rgb(45, 51, 59),       // #2d333b canvas.overlay
            text: Color::Rgb(173, 186, 199),       // #adbac7 fg.default
            muted: Color::Rgb(139, 148, 158),      // #8b949e readable muted
            border: Color::Rgb(84, 93, 104),       // #545d68 visible border
            accent: Color::Rgb(83, 155, 245),      // #539bf5 accent.fg
            success: Color::Rgb(87, 171, 90),      // #57ab5a success.fg
            warning: Color::Rgb(198, 144, 38),     // #c69026 attention.fg
            error: Color::Rgb(229, 83, 75),        // #e5534b danger.fg
            selected_bg: Color::Rgb(83, 155, 245), // #539bf5 accent.fg
            selected_fg: Color::Rgb(34, 39, 46),   // #22272e canvas.default
        },
    },
    PaletteDef {
        id: "high-contrast",
        tokens: Tokens {
            canvas: Color::Black,
            surface: Color::Black,
            text: Color::White,
            muted: Color::Gray,
            border: Color::White,
            accent: Color::Yellow,
            success: Color::Green,
            warning: Color::Yellow,
            error: Color::Red,
            selected_bg: Color::White,
            selected_fg: Color::Black,
        },
    },
    PaletteDef {
        id: "no-color",
        tokens: Tokens {
            canvas: Color::Reset,
            surface: Color::Reset,
            text: Color::Reset,
            muted: Color::Reset,
            border: Color::Reset,
            accent: Color::Reset,
            success: Color::Reset,
            warning: Color::Reset,
            error: Color::Reset,
            selected_bg: Color::Reset,
            selected_fg: Color::Reset,
        },
    },
];

/// Variant order paired one-to-one with `PALETTES`. Keeping the mapping here
/// makes `all()`, `palette_index`, `parse_id` and `palette()` agree by
/// construction instead of by four hand-maintained match arms.
static PALETTE_ORDER: [Palette; 19] = [
    Palette::Cream,
    Palette::Dark,
    Palette::CatppuccinMocha,
    Palette::CatppuccinLatte,
    Palette::Nord,
    Palette::Everforest,
    Palette::TokyoNight,
    Palette::Gruvbox,
    Palette::RosePineDawn,
    Palette::RosePineMoon,
    Palette::SolarizedLight,
    Palette::SolarizedDark,
    Palette::Kanagawa,
    Palette::AyuMirage,
    Palette::FlexokiLight,
    Palette::FlexokiDark,
    Palette::GithubDarkDimmed,
    Palette::HighContrast,
    Palette::NoColor,
];

/// Picker display names, in the same order as `PALETTE_ORDER`.
static PALETTE_LABELS: [&str; 19] = [
    "Cream",
    "Dark",
    "Catppuccin Mocha",
    "Catppuccin Latte",
    "Nord",
    "Everforest",
    "Tokyo Night",
    "Gruvbox",
    "Rosé Pine Dawn",
    "Rosé Pine Moon",
    "Solarized Light",
    "Solarized Dark",
    "Kanagawa",
    "Ayu Mirage",
    "Flexoki Light",
    "Flexoki Dark",
    "GitHub Dark Dimmed",
    "High Contrast",
    "No Color",
];

// ── Contrast, measured rather than assumed ────────────────────────────────
//
// Every theme in the registry is hand-picked from a published scheme, and a
// published scheme is designed for a terminal emulator, not for a dense TUI:
// the same colour can sit on the canvas, on a raised panel and under a selected
// row. WCAG 2 puts numbers on that — 4.5:1 for text, 3:1 for large text and UI
// shapes — and the numbers are checkable, so they are checked instead of
// trusted. Lightness is the only thing adjusted: hue and chroma are what makes
// a theme recognisable, and moving them would turn "dimmed GitHub" into "some
// dark theme".

/// WCAG relative luminance of a true-colour cell.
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

/// Harmonised tokens are a pure function of the immutable registry. Cache them
/// once: a debug frame calls `tokens()` dozens of times, and re-running the
/// contrast lift (floating-point powf loops) on every call was a measurable
/// per-frame cost on slow runners.
static HARMONIZED_PALETTES: std::sync::OnceLock<[Tokens; 19]> = std::sync::OnceLock::new();

/// Dark palettes paint the page pure black, with one raised light-black
/// surface for user-turn bands, code blocks, cards, and overlays. The composer
/// stays on `canvas` and is defined by its mode-colored border.
const DARK_CANVAS: Color = Color::Rgb(0, 0, 0);
const DARK_SURFACE: Color = Color::Rgb(26, 26, 26);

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

// An atomic rather than a OnceLock: `/set-theme` changes the palette at runtime,
// so `tokens()` must follow it. The stored u8 is a plain index into PALETTES and
// every write is a store, so repeated `init_palette` calls overwrite cleanly.
// Under `cfg(test)` the slot is thread-local: palette tests run in parallel on
// the test harness and must not recolor a frame another test is asserting on.
#[cfg(not(test))]
static ACTIVE_PALETTE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

#[cfg(test)]
thread_local! {
    static ACTIVE_PALETTE: std::cell::Cell<u8> = const { std::cell::Cell::new(u8::MAX) };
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

/// Serializes tests that switch the process-global palette against tests
/// that sample `tokens()`: a switch landing between a sample and a draw
/// makes the sampled colour stale. Poison is recovered so one panicking
/// palette test cannot cascade into the rest.
#[cfg(test)]
static PALETTE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) fn palette_test_guard() -> std::sync::MutexGuard<'static, ()> {
    PALETTE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod token_tests {
    use super::*;

    const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color::Rgb(r, g, b)
    }

    #[test]
    fn every_palette_is_readable_where_it_is_drawn() {
        for &p in Palette::all() {
            let t = Tokens::for_palette(p);
            if p == Palette::NoColor {
                continue;
            }
            let floor = |what: &str, a: Color, b: Color, need: f64| {
                let Some(found) = contrast(a, b) else {
                    return; // an ANSI name has no luminance to check
                };
                assert!(
                    found >= need,
                    "{p:?}: {what} is {found:.2}:1, needs {need:.1}:1"
                );
            };
            floor("text on canvas", t.text, t.canvas, 7.0);
            floor("text on surface", t.text, t.surface, 7.0);
            floor("muted on canvas", t.muted, t.canvas, 3.0);
            floor("muted on surface", t.muted, t.surface, 3.0);
            floor("accent on surface", t.accent, t.surface, 3.0);
            floor("success on surface", t.success, t.surface, 3.0);
            floor("warning on surface", t.warning, t.surface, 3.0);
            floor("error on surface", t.error, t.surface, 3.0);
            floor("border on surface", t.border, t.surface, 1.5);
            floor(
                "selected text on selection",
                t.selected_fg,
                t.selected_bg,
                4.5,
            );
        }
    }

    #[test]
    fn a_palette_that_fails_contrast_is_lifted_rather_than_replaced() {
        // A near-invisible theme: every ink close to its canvas. This is what a
        // hand-picked scheme looks like when it was tuned for one surface.
        let broken = Tokens {
            canvas: rgb(20, 20, 24),
            surface: rgb(30, 30, 36),
            text: rgb(40, 40, 44),
            muted: rgb(52, 52, 58),
            border: rgb(45, 45, 50),
            accent: rgb(60, 90, 200),
            success: rgb(40, 80, 50),
            warning: rgb(90, 80, 40),
            error: rgb(90, 40, 40),
            selected_bg: rgb(50, 50, 60),
            selected_fg: rgb(70, 70, 80),
        };
        let fixed = broken.harmonized();
        assert!(contrast(fixed.text, fixed.canvas).unwrap() >= 7.0);
        assert!(contrast(fixed.muted, fixed.surface).unwrap() >= 3.0);
        assert!(contrast(fixed.accent, fixed.surface).unwrap() >= 3.0);
        assert!(contrast(fixed.selected_fg, fixed.selected_bg).unwrap() >= 4.5);
        // Lightness moved; hue did not. A blue accent must still be blue.
        let Color::Rgb(r, _, b) = fixed.accent else {
            panic!("accent stays a true colour");
        };
        assert!(b > r, "the accent keeps its blue bias");
    }

    #[test]
    fn every_palette_has_distinct_roles() {
        for &p in Palette::all() {
            let t = Tokens::for_palette(p);
            if p == Palette::NoColor {
                continue; // checked separately: every role is Reset by design
            }
            assert!(t.colored(), "{p:?} must carry colour");
            assert_ne!(t.text, t.muted, "{p:?}: muted must be a lighter step");
            assert_ne!(t.accent, t.error, "{p:?}: accent is not error");
            assert_ne!(t.selected_bg, t.canvas, "{p:?}: selection must be visible");
            // High contrast deliberately uses a white border on black; the
            // tonal-step rule applies only to the audited colour scales.
            if p != Palette::HighContrast {
                assert_ne!(t.text, t.border, "{p:?}: border must be a lighter step");
            }
        }
    }

    #[test]
    fn production_panes_never_pick_raw_colours() {
        // The transcript, Deck, Focus, markdown and card renderers already have
        // this guard. These are the surfaces that shipped with ANSI constants
        // and silently ignored every palette; keep them on the same role map.
        let sources = [
            ("rail.rs", include_str!("rail.rs")),
            ("agents/goal.rs", include_str!("agents/goal.rs")),
            ("agents/plan.rs", include_str!("agents/plan.rs")),
            ("agents/trace.rs", include_str!("agents/trace.rs")),
            ("panes/tasks.rs", include_str!("panes/tasks.rs")),
            ("panes/diff.rs", include_str!("panes/diff.rs")),
        ];
        for (name, source) in sources {
            let production = source.split("#[cfg(test)]").next().unwrap_or(source);
            assert!(
                !production.contains("Color::"),
                "{name} must use semantic tokens, not raw Color::"
            );
        }
    }

    #[test]
    fn dark_palettes_paint_on_true_black_and_light_palettes_keep_paper() {
        for &p in Palette::all() {
            if p == Palette::NoColor {
                continue;
            }
            let raw = PALETTES[palette_index(p) as usize].tokens;
            let t = Tokens::for_palette(p);
            let is_dark = matches!(
                raw.canvas,
                Color::Rgb(..) if luminance(raw.canvas).unwrap_or(1.0) < 0.5
            );
            if is_dark {
                assert_eq!(t.canvas, DARK_CANVAS, "{p:?} canvas not pure black");
                assert_eq!(t.surface, DARK_SURFACE, "{p:?} surface not light black");
                assert_ne!(t.surface, t.canvas, "{p:?} user band vanished into black");
            } else if raw.canvas != Color::Black {
                assert_ne!(
                    t.canvas,
                    Color::Rgb(0, 0, 0),
                    "{p:?} light canvas turned black"
                );
            }
        }
    }

    #[test]
    fn every_palette_text_and_background_are_distinct() {
        for &p in Palette::all() {
            if p == Palette::NoColor {
                continue;
            }
            let t = Tokens::for_palette(p);
            assert_ne!(t.text, t.canvas, "{p:?}: text must be readable on canvas");
            if p != Palette::HighContrast {
                assert_ne!(t.border, t.text, "{p:?}: border must differ from text");
            }
        }
    }

    #[test]
    fn verified_hex_values_are_locked_in() {
        // A snapshot of the researched values: changing a swatch must be a
        // deliberate edit to this test as well as to the registry.
        let expected: [(Palette, Tokens); 19] = [
            (
                Palette::Cream,
                Tokens {
                    canvas: rgb(250, 244, 237),
                    surface: rgb(253, 253, 252),
                    text: rgb(33, 32, 28),
                    muted: rgb(99, 99, 94),
                    border: rgb(157, 156, 150),
                    accent: rgb(184, 67, 0),
                    success: rgb(33, 131, 88),
                    warning: rgb(154, 103, 0),
                    error: rgb(206, 44, 49),
                    selected_bg: rgb(184, 67, 0),
                    selected_fg: rgb(255, 253, 252),
                },
            ),
            (
                Palette::Dark,
                Tokens {
                    canvas: rgb(17, 17, 16),
                    surface: rgb(28, 28, 26),
                    text: rgb(238, 238, 236),
                    muted: rgb(181, 179, 173),
                    border: rgb(90, 89, 84),
                    accent: rgb(255, 160, 87),
                    success: rgb(61, 214, 140),
                    warning: rgb(235, 193, 119),
                    error: rgb(255, 149, 146),
                    selected_bg: rgb(255, 160, 87),
                    selected_fg: rgb(17, 17, 16),
                },
            ),
            (
                Palette::CatppuccinMocha,
                Tokens {
                    canvas: rgb(30, 30, 46),
                    surface: rgb(24, 24, 37),
                    text: rgb(205, 214, 244),
                    muted: rgb(166, 173, 200),
                    border: rgb(88, 91, 112),
                    accent: rgb(137, 180, 250),
                    success: rgb(166, 227, 161),
                    warning: rgb(249, 226, 175),
                    error: rgb(243, 139, 168),
                    selected_bg: rgb(203, 166, 247),
                    selected_fg: rgb(30, 30, 46),
                },
            ),
            (
                Palette::CatppuccinLatte,
                Tokens {
                    canvas: rgb(239, 241, 245),
                    surface: rgb(230, 233, 239),
                    text: rgb(76, 79, 105),
                    muted: rgb(108, 111, 133),
                    border: rgb(172, 176, 190),
                    accent: rgb(30, 102, 245),
                    success: rgb(64, 160, 43),
                    warning: rgb(223, 142, 29),
                    error: rgb(210, 15, 57),
                    selected_bg: rgb(136, 57, 239),
                    selected_fg: rgb(239, 241, 245),
                },
            ),
            (
                Palette::Nord,
                Tokens {
                    canvas: rgb(46, 52, 64),
                    surface: rgb(59, 66, 82),
                    text: rgb(216, 222, 233),
                    muted: rgb(139, 149, 167),
                    border: rgb(94, 106, 130),
                    accent: rgb(136, 192, 208),
                    success: rgb(163, 190, 140),
                    warning: rgb(235, 203, 139),
                    error: rgb(191, 97, 106),
                    selected_bg: rgb(136, 192, 208),
                    selected_fg: rgb(46, 52, 64),
                },
            ),
            (
                Palette::Everforest,
                Tokens {
                    canvas: rgb(45, 53, 59),
                    surface: rgb(52, 63, 68),
                    text: rgb(211, 198, 170),
                    muted: rgb(133, 146, 137),
                    border: rgb(85, 99, 90),
                    accent: rgb(167, 192, 128),
                    success: rgb(131, 192, 146),
                    warning: rgb(219, 188, 127),
                    error: rgb(230, 126, 128),
                    selected_bg: rgb(167, 192, 128),
                    selected_fg: rgb(45, 53, 59),
                },
            ),
            (
                Palette::TokyoNight,
                Tokens {
                    canvas: rgb(26, 27, 38),
                    surface: rgb(36, 40, 59),
                    text: rgb(192, 202, 245),
                    muted: rgb(122, 130, 168),
                    border: rgb(79, 87, 130),
                    accent: rgb(122, 162, 247),
                    success: rgb(158, 206, 106),
                    warning: rgb(224, 175, 104),
                    error: rgb(247, 118, 142),
                    selected_bg: rgb(122, 162, 247),
                    selected_fg: rgb(26, 27, 38),
                },
            ),
            (
                Palette::Gruvbox,
                Tokens {
                    canvas: rgb(40, 40, 40),
                    surface: rgb(50, 48, 47),
                    text: rgb(235, 219, 178),
                    muted: rgb(168, 153, 132),
                    border: rgb(102, 92, 84),
                    accent: rgb(254, 128, 25),
                    success: rgb(184, 187, 38),
                    warning: rgb(250, 189, 47),
                    error: rgb(251, 73, 52),
                    selected_bg: rgb(254, 128, 25),
                    selected_fg: rgb(40, 40, 40),
                },
            ),
            (
                Palette::RosePineDawn,
                Tokens {
                    canvas: rgb(250, 244, 237),
                    surface: rgb(255, 250, 243),
                    text: rgb(87, 82, 121),
                    muted: rgb(111, 106, 138),
                    border: rgb(142, 135, 158),
                    accent: rgb(40, 105, 131),
                    success: rgb(58, 112, 95),
                    warning: rgb(138, 95, 0),
                    error: rgb(169, 79, 103),
                    selected_bg: rgb(40, 105, 131),
                    selected_fg: rgb(255, 250, 243),
                },
            ),
            (
                Palette::RosePineMoon,
                Tokens {
                    canvas: rgb(35, 33, 54),
                    surface: rgb(42, 39, 63),
                    text: rgb(224, 222, 244),
                    muted: rgb(144, 140, 170),
                    border: rgb(115, 115, 143),
                    accent: rgb(196, 167, 231),
                    success: rgb(156, 207, 216),
                    warning: rgb(246, 193, 119),
                    error: rgb(235, 111, 146),
                    selected_bg: rgb(196, 167, 231),
                    selected_fg: rgb(35, 33, 54),
                },
            ),
            (
                Palette::SolarizedLight,
                Tokens {
                    canvas: rgb(253, 246, 227),
                    surface: rgb(238, 232, 213),
                    text: rgb(88, 110, 117),
                    muted: rgb(95, 116, 123),
                    border: rgb(127, 144, 146),
                    accent: rgb(31, 111, 159),
                    success: rgb(95, 116, 0),
                    warning: rgb(138, 95, 0),
                    error: rgb(194, 47, 44),
                    selected_bg: rgb(31, 111, 159),
                    selected_fg: rgb(253, 246, 227),
                },
            ),
            (
                Palette::SolarizedDark,
                Tokens {
                    canvas: rgb(0, 43, 54),
                    surface: rgb(7, 54, 66),
                    text: rgb(147, 161, 161),
                    muted: rgb(122, 149, 153),
                    border: rgb(58, 127, 141),
                    accent: rgb(63, 159, 232),
                    success: rgb(133, 153, 0),
                    warning: rgb(181, 137, 0),
                    error: rgb(232, 107, 95),
                    selected_bg: rgb(38, 139, 210),
                    selected_fg: rgb(0, 43, 54),
                },
            ),
            (
                Palette::Kanagawa,
                Tokens {
                    canvas: rgb(31, 31, 40),
                    surface: rgb(42, 42, 55),
                    text: rgb(220, 215, 186),
                    muted: rgb(166, 166, 156),
                    border: rgb(107, 107, 133),
                    accent: rgb(126, 156, 216),
                    success: rgb(152, 187, 108),
                    warning: rgb(230, 195, 132),
                    error: rgb(228, 104, 118),
                    selected_bg: rgb(126, 156, 216),
                    selected_fg: rgb(31, 31, 40),
                },
            ),
            (
                Palette::AyuMirage,
                Tokens {
                    canvas: rgb(31, 36, 48),
                    surface: rgb(40, 46, 59),
                    text: rgb(204, 202, 194),
                    muted: rgb(154, 154, 152),
                    border: rgb(82, 96, 113),
                    accent: rgb(255, 204, 102),
                    success: rgb(166, 204, 112),
                    warning: rgb(255, 143, 64),
                    error: rgb(242, 135, 121),
                    selected_bg: rgb(255, 204, 102),
                    selected_fg: rgb(31, 36, 48),
                },
            ),
            (
                Palette::FlexokiLight,
                Tokens {
                    canvas: rgb(255, 252, 240),
                    surface: rgb(242, 240, 229),
                    text: rgb(16, 15, 15),
                    muted: rgb(111, 110, 105),
                    border: rgb(183, 181, 172),
                    accent: rgb(32, 94, 166),
                    success: rgb(102, 128, 11),
                    warning: rgb(188, 82, 21),
                    error: rgb(175, 48, 41),
                    selected_bg: rgb(32, 94, 166),
                    selected_fg: rgb(255, 252, 240),
                },
            ),
            (
                Palette::FlexokiDark,
                Tokens {
                    canvas: rgb(16, 15, 15),
                    surface: rgb(28, 27, 26),
                    text: rgb(206, 205, 195),
                    muted: rgb(135, 133, 128),
                    border: rgb(87, 86, 83),
                    accent: rgb(67, 133, 190),
                    success: rgb(135, 154, 57),
                    warning: rgb(208, 162, 21),
                    error: rgb(209, 77, 65),
                    selected_bg: rgb(67, 133, 190),
                    selected_fg: rgb(16, 15, 15),
                },
            ),
            (
                Palette::GithubDarkDimmed,
                Tokens {
                    canvas: rgb(34, 39, 46),
                    surface: rgb(45, 51, 59),
                    text: rgb(173, 186, 199),
                    muted: rgb(139, 148, 158),
                    border: rgb(84, 93, 104),
                    accent: rgb(83, 155, 245),
                    success: rgb(87, 171, 90),
                    warning: rgb(198, 144, 38),
                    error: rgb(229, 83, 75),
                    selected_bg: rgb(83, 155, 245),
                    selected_fg: rgb(34, 39, 46),
                },
            ),
            (
                Palette::HighContrast,
                Tokens {
                    canvas: Color::Black,
                    surface: Color::Black,
                    text: Color::White,
                    muted: Color::Gray,
                    border: Color::White,
                    accent: Color::Yellow,
                    success: Color::Green,
                    warning: Color::Yellow,
                    error: Color::Red,
                    selected_bg: Color::White,
                    selected_fg: Color::Black,
                },
            ),
            (
                Palette::NoColor,
                Tokens {
                    canvas: Color::Reset,
                    surface: Color::Reset,
                    text: Color::Reset,
                    muted: Color::Reset,
                    border: Color::Reset,
                    accent: Color::Reset,
                    success: Color::Reset,
                    warning: Color::Reset,
                    error: Color::Reset,
                    selected_bg: Color::Reset,
                    selected_fg: Color::Reset,
                },
            ),
        ];
        // The lock is on the declared values: harmonisation may lift a colour
        // that fails contrast, but it must never silently rewrite the table.
        for (p, want) in expected {
            assert_eq!(PALETTES[palette_index(p) as usize].tokens, want, "{p:?}");
        }
    }

    #[test]
    fn mode_signal_separates_calm_modes_from_caution_and_autonomy() {
        use crate::mode::{Autonomy, Mode};
        for &p in Palette::all() {
            let t = Tokens::for_palette(p);
            for mode in [Mode::Build, Mode::Ask, Mode::Review] {
                assert_eq!(
                    mode_signal(mode, Autonomy::Ask, t),
                    t.accent,
                    "{p:?} {mode:?} with Ask autonomy"
                );
                for autonomy in [Autonomy::AcceptEdits, Autonomy::Auto] {
                    assert_eq!(
                        mode_signal(mode, autonomy, t),
                        t.warning,
                        "{p:?} {mode:?} with {autonomy:?}"
                    );
                }
            }
            for mode in [Mode::Plan, Mode::Debug] {
                assert_eq!(
                    mode_signal(mode, Autonomy::Ask, t),
                    t.warning,
                    "{p:?} {mode:?}"
                );
            }
        }
    }

    #[test]
    fn no_color_has_no_colour_but_keeps_roles() {
        let t = Tokens::for_palette(Palette::NoColor);
        assert!(!t.colored());
        for role in [
            t.canvas,
            t.surface,
            t.text,
            t.muted,
            t.border,
            t.accent,
            t.success,
            t.warning,
            t.error,
            t.selected_bg,
            t.selected_fg,
        ] {
            assert_eq!(role, Color::Reset);
        }
    }

    #[test]
    fn parse_id_round_trips_for_every_palette() {
        for &p in Palette::all() {
            let id = p.id();
            assert_eq!(Palette::parse_id(id), Some(p), "{id}");
            assert_eq!(
                Palette::parse_id(id.to_ascii_uppercase().as_str()),
                Some(p),
                "{id}"
            );
            assert_eq!(Palette::parse_id(&format!("  {id}  ")), Some(p), "{id}");
            let label = p.label();
            assert_eq!(Palette::parse_id(label), Some(p), "label {label}");
            assert_eq!(
                Palette::parse_id(&label.to_ascii_lowercase()),
                Some(p),
                "lowercase label {label}"
            );
            assert_eq!(
                Palette::parse_id(&label.replace(' ', "-").to_ascii_lowercase()),
                Some(p),
                "hyphenated label {label}"
            );
        }
        assert_eq!(Palette::parse_id("light"), Some(Palette::Cream));
        assert_eq!(
            Palette::parse_id("default"),
            Some(Palette::GithubDarkDimmed)
        );
        assert_eq!(Palette::parse_id("contrast"), Some(Palette::HighContrast));
        assert_eq!(Palette::parse_id("not-a-theme"), None);
    }

    #[test]
    fn registry_is_one_to_one_and_indexed() {
        assert_eq!(Palette::all().len(), PALETTES.len());
        assert_eq!(PALETTE_LABELS.len(), PALETTES.len());
        let mut ids = std::collections::HashSet::new();
        let mut labels = std::collections::HashSet::new();
        for (idx, &p) in Palette::all().iter().enumerate() {
            assert_eq!(palette_index(p), idx as u8);
            assert!(ids.insert(p.id()), "duplicate id: {}", p.id());
            assert!(labels.insert(p.label()), "duplicate label: {}", p.label());
            assert_eq!(Tokens::for_palette(p), PALETTES[idx].tokens.harmonized());
        }
        assert_eq!(ids.len(), PALETTES.len());
        assert_eq!(labels.len(), PALETTES.len());
    }

    #[test]
    fn no_color_env_overrides_palette_choice() {
        assert_eq!(Palette::from_env(Theme::NoColor), Palette::NoColor);
        assert_eq!(
            Palette::from_env(Theme::HighContrast),
            Palette::HighContrast
        );
    }

    #[test]
    fn init_palette_follows_repeated_calls() {
        let _guard = palette_test_guard();
        // An AtomicU8 store overwrites cleanly: the picker can call this on
        // every cursor move and again on Enter without a one-shot lock.
        for &p in Palette::all() {
            init_palette(p);
            assert_eq!(palette(), p);
            assert_eq!(tokens(), Tokens::for_palette(p));
        }
        // Leave the thread's palette slot as it was found (env-derived default).
        ACTIVE_PALETTE.with(|slot| slot.set(u8::MAX));
    }
}

/// Screen reader output formatter
pub struct ScreenReaderOutput;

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
/vault sync [--project ID | --team ID] sync local beliefs with the console /vault or team projection (plaintext, not the encrypted snapshot)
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

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;
    use ratatui::style::Modifier;

    #[test]
    fn no_color_yields_the_plain_theme() {
        assert_eq!(theme_for(Some("1"), None), Some(Theme::NoColor));
        assert_eq!(theme_for(Some("anything"), None), Some(Theme::NoColor));
        assert_eq!(theme_for(None, Some("dumb")), Some(Theme::NoColor));
        assert_eq!(theme_for(None, Some("DUMB")), Some(Theme::NoColor));
    }

    #[test]
    fn an_empty_or_absent_setting_changes_nothing() {
        // The NO_COLOR spec: presence with a non-empty value means "no colour".
        assert_eq!(theme_for(Some(""), None), None);
        assert_eq!(theme_for(None, Some("xterm-256color")), None);
        assert_eq!(theme_for(None, None), None);
    }

    #[test]
    fn stripping_a_frame_leaves_glyphs_and_modifiers() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 2, 1));
        buffer[(0, 0)]
            .set_symbol("x")
            .set_fg(Color::Red)
            .set_bg(Color::Blue);
        buffer[(0, 0)].modifier = Modifier::BOLD;
        buffer[(1, 0)].set_symbol("y").set_fg(Color::Green);

        strip_colors(&mut buffer);

        assert_eq!(buffer[(0, 0)].symbol(), "x");
        assert_eq!(buffer[(0, 0)].fg, Color::Reset);
        assert_eq!(buffer[(0, 0)].bg, Color::Reset);
        assert_eq!(buffer[(0, 0)].modifier, Modifier::BOLD);
        assert_eq!(buffer[(1, 0)].fg, Color::Reset);
    }

    #[test]
    fn no_color_selection_arms_the_strip() {
        // The picker path in one line: a palette choice derives the app
        // theme, and the derived theme arms the strip gate.
        assert_eq!(Palette::NoColor.theme(), Theme::NoColor);
        assert!(strip_armed(Palette::NoColor.theme(), Palette::NoColor));
        // The palette arm alone (a preview, before Enter synced the theme)
        // already arms it.
        assert!(strip_armed(Theme::Default, Palette::NoColor));
        // The pre-existing environment signal still arms it on its own.
        assert!(strip_armed(Theme::NoColor, Palette::Dark));
    }

    #[test]
    fn only_the_accessibility_palettes_derive_a_non_default_theme() {
        for &p in Palette::all() {
            let expected = match p {
                Palette::NoColor => Theme::NoColor,
                Palette::HighContrast => Theme::HighContrast,
                _ => Theme::Default,
            };
            assert_eq!(p.theme(), expected, "{p:?}");
            // No coloured palette arms the strip by itself; high contrast
            // keeps its colours, so it must not arm it either.
            assert_eq!(
                strip_armed(Theme::Default, p),
                p == Palette::NoColor,
                "{p:?}"
            );
        }
        assert!(!strip_armed(Theme::HighContrast, Palette::HighContrast));
    }
}
