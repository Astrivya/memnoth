//! ModelsOverlay: the one model surface — browse, search, compare, switch.
//!
//! The list is the provider's own. Each provider's `GET /models` answer is
//! cached in [`App`](crate::tui::app::App) and shared by every open of this
//! screen, so a list fetched once does not have to be fetched again. Opening
//! asks only for lists that are missing or stale. Storing a key invalidates that
//! provider's cache and starts its request immediately, whichever provider the
//! session happens to be configured for — that is what removes the old
//! "restart before the new provider's models appear" step.
//!
//! The fetch is asynchronous because a synchronous one blocks the draw: the old
//! `R` froze the frame for up to eight seconds, timeout included.
//!
//! `Enter` writes `[provider]` and saves it, but only for a provider that could
//! actually run the turn — selecting a model on a keyless provider used to look
//! like a switch and fail on the next message.
//!
//! The turn path reads `app.config`, not the startup snapshot, so the next
//! message uses the new model without restarting the session.
//!
//! Typing searches from the moment the screen opens — there is no prefix
//! key — and the arrows belong to the focused zone: the tab bar answers
//! `←/→` with a tab, a model row with the reasoning effort, and `↑` past the
//! first row reaches the tab bar. `tab` moves between the zones. The mouse
//! does the same work: tabs, rows, the reasoning column, and the wheel.
//!
//! Keys:
//!   type                     search (backspace edits, esc clears)
//!   ↑/↓ PgUp/PgDn Home/End   move between models
//!   ←/→                      reasoning on a model; tab on the tab bar
//!   Enter                    use this model for the session, and save it
//!   Tab                      tab bar / models
//!   alt+s / ctrl+S           sort field / direction
//!   alt+1..6, alt+0          provider filter / clear
//!   alt+f                    favorite (persisted in `[ui]`)
//!   alt+c                    compare with the current model
//!   alt+i                    details
//!   alt+r / ctrl+R           refresh the provider you are viewing
//!   esc                      clear the filter, then close

/// One compiled-in catalogue row: id, label, provider, context window, max
/// output, tools, vision, structured JSON.
type CatalogueRow = (
    &'static str,
    &'static str,
    &'static str,
    u32,
    u32,
    bool,
    bool,
    bool,
);

use crate::output::ellipsize;
use crate::provider::{Kind, Settings, builtin_price};
use crate::tui::app::{App, ModelsLoaded};
use crate::tui::overlays::provider_key::{KeyForm, KeyInput};
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Cell, HighlightSpacing, Paragraph, Row, Table, TableState};

/// One model, as the browser shows it.
///
/// `connected` is decided when the list is built, not per frame: reading the
/// credential store is a blocking call and a table redraws sixty times a second.
#[derive(Debug, Clone)]
pub(crate) struct ModelRow {
    pub id: String,
    pub label: String,
    pub provider: String,
    pub context: u32,
    pub max_output: u32,
    pub input_per_mtok: Option<f64>,
    pub output_per_mtok: Option<f64>,
    /// Effort levels the model's API actually accepts.
    pub variants: Vec<String>,
    pub tools: bool,
    pub vision: bool,
    pub json: bool,
    pub deprecated: bool,
    /// Came from the provider's own `GET /models`, not from this build.
    /// Kept for the source line in the header; the row no longer repeats it.
    pub live: bool,
    pub connected: bool,
    /// Lowercase fields the search sees, built once so typing does not rebuild
    /// the strings per row per keystroke. Apart from id, label and provider this
    /// holds derived aliases (the tail of a gateway id, a separator-free id)
    /// and capability tags, so a person who knows only part of a name, a
    /// provider, or a capability still finds the row.
    search_fields: Vec<String>,
}

impl ModelRow {
    fn refresh_search_fields(&mut self) {
        let mut fields = vec![
            self.id.to_ascii_lowercase(),
            self.label.to_ascii_lowercase(),
            self.provider.to_ascii_lowercase(),
        ];
        // Preset projection: display name, key env var(s), aliases (`zen`)
        // and the billing lane are all words a person may type instead of
        // the canonical id. These only extend the field list; scoring is
        // unchanged.
        if let Some(info) = memnoth_provider_registry::provider_by_name(&self.provider) {
            fields.push(info.display_name.to_ascii_lowercase());
            if !info.api_key_env_var.is_empty() {
                fields.push(info.api_key_env_var.to_ascii_lowercase());
            }
            if let Some(alt) = info.alt_key_env_var {
                fields.push(alt.to_ascii_lowercase());
            }
            match memnoth_provider_registry::billing_for(&self.provider) {
                memnoth_provider_registry::Billing::IncludedUsage => {
                    fields.push("included usage".to_string());
                    fields.push("included".to_string());
                }
                memnoth_provider_registry::Billing::Payg if !info.is_local => {
                    fields.push("payg".to_string());
                    fields.push("pay as you go".to_string());
                }
                _ => {}
            }
        }
        if let Some(extra) = memnoth_provider_registry::extras_for(&self.provider) {
            for alias in extra.aliases {
                fields.push((*alias).to_ascii_lowercase());
            }
        }
        // The tail of `anthropic/claude-sonnet-4.5` is what people say out
        // loud; the compact form lets `gpt4o` hit `gpt-4o` as a verbatim
        // substring instead of only as a scattered subsequence.
        if let Some((_, tail)) = self.id.split_once('/') {
            fields.push(tail.to_ascii_lowercase());
        }
        let compact: String = self
            .id
            .chars()
            .filter(|ch| !matches!(ch, '-' | '_' | '/' | '.' | ' '))
            .collect();
        if !compact.is_empty() && compact != self.id {
            fields.push(compact);
        }
        // Capability tags are searchable too: "vision" and "high" are the
        // words people reach for when they do not know an id.
        if self.tools {
            fields.push("tools".to_string());
        }
        if self.vision {
            fields.push("vision".to_string());
        }
        if self.json {
            fields.push("json".to_string());
        }
        for effort in &self.variants {
            fields.push(effort.to_ascii_lowercase());
        }
        self.search_fields = fields;
    }
}

/// Score bands. The gaps are wide enough that a weak token on one row cannot
/// outrank a row where every token landed strongly. Lower is better.
///
/// Exact (a whole field or word) beats prefix, which beats a mid-word
/// substring, which beats an ordered subsequence, which beats a one-character
/// typo. Verbatim hits always win, and the typo band — the one that can
/// surprise — is the last resort, never the first thing offered.
const SCORE_EXACT: u32 = 0;
const SCORE_PREFIX: u32 = 64;
const SCORE_SUBSTRING: u32 = 128;
const SCORE_SUBSEQUENCE: u32 = 1024;
const SCORE_TYPO: u32 = 2048;

/// How well one row answers a query. Lower is better; `None` means it does not
/// answer at all.
///
/// Every whitespace-separated token must land somewhere in the searchable
/// text, as a substring, as letters in order, or — for tokens of four or more
/// characters — as a single-character mistake. Empty queries score zero and
/// show every row.
fn search_score(row: &ModelRow, query: &str) -> Option<u32> {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    let mut total = 0u32;
    for token in query.split_whitespace() {
        total = total.saturating_add(token_score(&row.search_fields, token)?);
    }
    Some(total)
}

/// The best field for one token wins: a model is findable by its id, its
/// display name, its provider, an alias or a tag without the query having to
/// say which one it meant.
fn token_score(fields: &[String], token: &str) -> Option<u32> {
    fields
        .iter()
        .filter_map(|field| field_token_score(field, token))
        .min()
}

/// The best way one token can land in one lowercase field.
fn field_token_score(field: &str, token: &str) -> Option<u32> {
    if field.is_empty() || token.is_empty() {
        return None;
    }
    let mut best: Option<u32> = None;

    // A verbatim substring, including one that crosses a separator
    // (`claude-sonnet` in an id). A whole-field hit is exact, position zero is
    // a prefix, a word boundary is a word prefix, and anything else is a
    // mid-word substring ranked by where it starts.
    if let Some(at) = field.find(token) {
        if field == token {
            consider(&mut best, SCORE_EXACT);
        } else if at == 0 {
            consider(&mut best, SCORE_PREFIX);
        } else if is_word_start(field, at) {
            consider(&mut best, SCORE_PREFIX + at.min(31) as u32);
        } else {
            consider(&mut best, SCORE_SUBSTRING + at.min(512) as u32);
        }
    }

    // A whole word equal to the token is the strongest verbatim hit:
    // `sonnet` lands on the word in `claude-sonnet-4-5`.
    for word in field.split(|ch: char| !ch.is_alphanumeric()) {
        if word.is_empty() {
            continue;
        }
        if word == token {
            consider(&mut best, SCORE_EXACT);
            break;
        }
        if word.starts_with(token) {
            let at = field.find(word).unwrap_or(0);
            consider(&mut best, SCORE_PREFIX + at.min(31) as u32);
        }
    }
    if best == Some(SCORE_EXACT) {
        return best;
    }

    // Ordered subsequence: separators and unrelated letters can be skipped,
    // so `gpt4o` reaches `gpt-4o` and `sonnet` reaches `claude-3-5-sonnet`.
    if let Some((first, span)) = subsequence_span(field, token) {
        consider(
            &mut best,
            SCORE_SUBSEQUENCE + first.min(512) as u32 + span.min(512) as u32 * 2,
        );
    }

    // One-character mistakes are the last resort, and only for tokens long
    // enough that a typo would otherwise make everything match. Both the
    // whole field and its words are candidates, so `gtp-5` finds `gpt-5`.
    if token.chars().count() >= 4 {
        if within_one_edit(token, field) {
            consider(&mut best, SCORE_TYPO);
        }
        for word in field.split(|ch: char| !ch.is_alphanumeric()) {
            if !word.is_empty()
                && let Some(at) = field.find(word)
                && within_one_edit(token, word)
            {
                consider(&mut best, SCORE_TYPO + at.min(512) as u32);
            }
        }
    }
    best
}

/// Keep the lowest score offered for a field.
fn consider(best: &mut Option<u32>, score: u32) {
    *best = Some(best.map_or(score, |current| current.min(score)));
}

/// Whether a byte offset in a field begins a word (the field start counts).
fn is_word_start(field: &str, at: usize) -> bool {
    at == 0
        || field[..at]
            .chars()
            .next_back()
            .is_none_or(|ch| !ch.is_alphanumeric())
}

/// The character offsets of the first and last letters of `needle` when it
/// appears in `haystack` in order, with any gaps skipped.
fn subsequence_span(haystack: &str, needle: &str) -> Option<(usize, usize)> {
    let mut positions = haystack.char_indices();
    let mut first = None;
    let mut last = 0usize;
    for wanted in needle.chars() {
        let (at, _) = positions.by_ref().find(|(_, ch)| *ch == wanted)?;
        if first.is_none() {
            first = Some(at);
        }
        last = at;
    }
    first.map(|first| (first, last.saturating_sub(first)))
}

/// Bounded edit distance ≤ 1: insert, delete, substitute, or swap two
/// neighbours. Longer strings and multi-character mistakes are rejected
/// without building a matrix, so a keystroke stays cheap on a long live list.
fn within_one_edit(left: &str, right: &str) -> bool {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    if left.len().abs_diff(right.len()) > 1 {
        return false;
    }
    if left.len() == right.len() {
        let mut differences = Vec::new();
        for (at, (a, b)) in left.iter().zip(&right).enumerate() {
            if a != b {
                differences.push(at);
                if differences.len() > 2 {
                    return false;
                }
            }
        }
        return match differences.as_slice() {
            [] | [_] => true,
            [first, second] => {
                *second == *first + 1
                    && left[*first] == right[*second]
                    && left[*second] == right[*first]
            }
            _ => false,
        };
    }
    // One insertion/deletion: walk both strings, allowing exactly one skip
    // in the longer one.
    let (short, long) = if left.len() < right.len() {
        (&left, &right)
    } else {
        (&right, &left)
    };
    let mut i = 0;
    let mut j = 0;
    let mut skipped = false;
    while i < short.len() && j < long.len() {
        if short[i] == long[j] {
            i += 1;
            j += 1;
        } else if skipped {
            return false;
        } else {
            skipped = true;
            j += 1;
        }
    }
    true
}

/// The catalogue this build ships.
///
/// Deliberately small and explicit: a table that tries to track every model is
/// wrong within a release. Prices come from the same table the cost estimator
/// uses, so the number on screen is the number in `session status`.
pub(crate) fn catalogue() -> Vec<ModelRow> {
    let specs: [CatalogueRow; 26] = [
        // id, label, provider, context, max output, tools, vision, json
        (
            "claude-sonnet-4-5",
            "Claude Sonnet 4.5",
            "anthropic",
            200_000,
            64_000,
            true,
            true,
            false,
        ),
        (
            "claude-opus-4-1",
            "Claude Opus 4.1",
            "anthropic",
            200_000,
            32_000,
            true,
            true,
            false,
        ),
        (
            "claude-haiku-4-5",
            "Claude Haiku 4.5",
            "anthropic",
            200_000,
            32_000,
            true,
            true,
            false,
        ),
        (
            "gpt-5", "GPT-5", "openai", 400_000, 128_000, true, true, true,
        ),
        ("o3", "o3", "openai", 200_000, 100_000, true, true, true),
        (
            "o4-mini", "o4-mini", "openai", 200_000, 100_000, true, true, true,
        ),
        (
            "gpt-4.1", "GPT-4.1", "openai", 1_000_000, 32_768, true, true, true,
        ),
        (
            "gpt-4.1-mini",
            "GPT-4.1 mini",
            "openai",
            1_000_000,
            32_768,
            true,
            true,
            true,
        ),
        (
            "gpt-4o", "GPT-4o", "openai", 128_000, 16_384, true, true, true,
        ),
        (
            "gpt-4o-mini",
            "GPT-4o mini",
            "openai",
            128_000,
            16_384,
            true,
            true,
            true,
        ),
        (
            "deepseek-chat",
            "DeepSeek Chat",
            "deepseek",
            128_000,
            8_192,
            true,
            false,
            true,
        ),
        (
            "deepseek-reasoner",
            "DeepSeek Reasoner",
            "deepseek",
            128_000,
            8_192,
            false,
            false,
            true,
        ),
        (
            "anthropic/claude-sonnet-4.5",
            "Claude Sonnet 4.5 (gateway)",
            "kilo",
            200_000,
            64_000,
            true,
            true,
            false,
        ),
        // Curated offline fallbacks for the new presets. Only OpenAI-wire
        // ids are listed: an Anthropic `/messages`-only id or a Google
        // `generateContent` model would be a broken route from this screen.
        // The live `GET /models` list remains authoritative and replaces these
        // rows as soon as it arrives.
        (
            "mistral-large-4-0",
            "Mistral Large 4",
            "mistral",
            256_000,
            32_768,
            true,
            false,
            true,
        ),
        (
            "mistral-small-latest",
            "Mistral Small",
            "mistral",
            128_000,
            32_768,
            true,
            false,
            true,
        ),
        (
            "ministral-8b-latest",
            "Ministral 8B",
            "mistral",
            128_000,
            32_768,
            true,
            false,
            true,
        ),
        (
            "ministral-3b-latest",
            "Ministral 3B",
            "mistral",
            128_000,
            32_768,
            true,
            false,
            true,
        ),
        (
            "codestral-latest",
            "Codestral",
            "mistral",
            128_000,
            32_768,
            true,
            false,
            true,
        ),
        (
            "opencode/gpt-4.1",
            "GPT-4.1 (OpenCode Console)",
            "opencode-console",
            200_000,
            32_768,
            true,
            true,
            true,
        ),
        (
            "opencode/gpt-4.1-mini",
            "GPT-4.1 mini (OpenCode Console)",
            "opencode-console",
            200_000,
            32_768,
            true,
            true,
            true,
        ),
        (
            "opencode/o3",
            "o3 (OpenCode Console)",
            "opencode-console",
            200_000,
            100_000,
            true,
            true,
            true,
        ),
        (
            "opencode-go/gpt-4.1",
            "GPT-4.1 (included in Go plan)",
            "opencode-go",
            200_000,
            32_768,
            true,
            true,
            true,
        ),
        (
            "opencode-go/gpt-4.1-mini",
            "GPT-4.1 mini (included in Go plan)",
            "opencode-go",
            200_000,
            32_768,
            true,
            true,
            true,
        ),
        (
            "gpt-4.1",
            "GPT-4.1 (Command Code)",
            "command-code",
            200_000,
            32_768,
            true,
            true,
            true,
        ),
        (
            "gpt-4.1-mini",
            "GPT-4.1 mini (Command Code)",
            "command-code",
            200_000,
            32_768,
            true,
            true,
            true,
        ),
        (
            "o3",
            "o3 (Command Code)",
            "command-code",
            200_000,
            100_000,
            true,
            true,
            true,
        ),
    ];

    specs
        .into_iter()
        .map(
            |(id, label, provider, context, max_output, tools, vision, json)| {
                // Included-usage lanes have no per-token rate to print, even
                // when a same-named model is priced on a pay-as-you-go lane.
                let pricing = if memnoth_provider_registry::billing_for(provider)
                    == memnoth_provider_registry::Billing::IncludedUsage
                {
                    None
                } else {
                    builtin_price(id)
                };
                let mut row = ModelRow {
                    id: id.to_string(),
                    label: label.to_string(),
                    provider: provider.to_string(),
                    context,
                    max_output,
                    input_per_mtok: pricing.map(|price| price.input_per_mtok),
                    output_per_mtok: pricing.map(|price| price.output_per_mtok),
                    variants: variants_for(id, provider),
                    tools,
                    vision,
                    json,
                    deprecated: false,
                    live: false,
                    connected: false,
                    search_fields: Vec::new(),
                };
                row.refresh_search_fields();
                row
            },
        )
        .collect()
}

/// The effort levels a model's API accepts, if any.
///
/// The predicate is the one the request path uses, so the arrows are offered on
/// exactly the models that will not answer 400 when the field is sent; the list
/// is empty everywhere else.
fn variants_for(id: &str, provider: &str) -> Vec<String> {
    crate::provider::reasoning_efforts_for(kind_of(provider), id)
}

/// Which tab is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    All,
    Connected,
    Favorites,
    Reasoning,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::All => "all",
            Tab::Connected => "ready",
            Tab::Favorites => "saved",
            Tab::Reasoning => "effort",
        }
    }
}

/// The two arrow zones. `Tabs` answers the horizontal arrows with a tab
/// change; `Table` answers them with the reasoning effort. Vertical arrows
/// cross between the two, so the keyboard reads as one grid rather than two
/// screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusZone {
    Tabs,
    /// The provider rail: up/down walks providers, enter filters to one — or
    /// asks for its key when it has none.
    Rail,
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SortField {
    #[default]
    Provider,
    Model,
    Context,
    Input,
    Output,
}

impl SortField {
    fn next(self) -> Self {
        match self {
            SortField::Provider => SortField::Model,
            SortField::Model => SortField::Context,
            SortField::Context => SortField::Input,
            SortField::Input => SortField::Output,
            SortField::Output => SortField::Provider,
        }
    }

    fn label(self) -> &'static str {
        match self {
            SortField::Provider => "provider",
            SortField::Model => "model",
            SortField::Context => "context",
            SortField::Input => "input price",
            SortField::Output => "output price",
        }
    }
}

/// One provider in the rail: what it is called, whether it has a key, how many
/// of its models the list holds, and whether the session is using it.
#[derive(Debug, Clone)]
pub(crate) struct RailEntry {
    pub name: String,
    pub display: String,
    pub ready: bool,
    pub count: usize,
    /// Whether that count came from the provider's own list rather than the
    /// compiled-in catalogue. An unknown count is not a count of one.
    pub loaded: bool,
    pub active: bool,
}

#[derive(Debug)]
pub struct ModelsOverlay {
    visible: bool,
    tab: Tab,
    rows: Vec<ModelRow>,
    filtered: Vec<usize>,
    selected: usize,
    table: TableState,
    search: String,
    /// Which zone owns the arrows: the tab bar or the model table. The search
    /// has no zone — typing always searches — so the horizontal arrows belong
    /// to whichever zone is focused, and `tab` moves between them.
    focus: FocusZone,
    /// Every provider this build knows, with the one thing the model rows cannot
    /// say on their own: whether it can answer at all. The rail is what makes a
    /// "no key" row fixable instead of merely refused.
    rail: Vec<RailEntry>,
    rail_selected: usize,
    rail_area: Rect,
    /// The key being typed for a provider the person just tried to use.
    key_form: Option<KeyForm>,
    /// The model that was chosen before the key turned out to be missing. Set so
    /// the choice survives the detour through the key field.
    wanted: Option<String>,
    /// Last frame's hit areas, so a click can be mapped to a tab or a row.
    tabs_area: Rect,
    table_area: Rect,
    /// The reasoning column's x range, for click-to-cycle.
    effort_col: (u16, u16),
    /// Each tab's x range on the tab line, so a click lands on the tab its
    /// label covers rather than on an equal quarter of the row.
    tab_zones: Vec<(u16, u16, Tab)>,
    favorites: Vec<String>,
    /// Effort chosen per model id, seeded from the config for the current one.
    efforts: std::collections::BTreeMap<String, String>,
    sort: SortField,
    descending: bool,
    provider_filter: Option<String>,
    compare: Option<usize>,
    /// First visible compare-popup line; arrows scroll it while it is up.
    compare_scroll: usize,
    note: Option<(bool, String)>,
    /// Providers whose own list has replaced their catalogue rows.
    live_for: std::collections::BTreeSet<String>,
    /// Providers being asked for their list right now. A set, not one slot:
    /// two providers can be loading at once and both are true.
    loading: std::collections::BTreeSet<String>,
    /// The model the session is using, read once per open. Reading the config
    /// in `render` meant a file and credential-store hit on every frame.
    current: Option<String>,
}

impl ModelsOverlay {
    pub fn new() -> Self {
        Self {
            visible: false,
            tab: Tab::All,
            rows: Vec::new(),
            filtered: Vec::new(),
            selected: 0,
            table: TableState::default(),
            search: String::new(),
            focus: FocusZone::Table,
            rail: Vec::new(),
            rail_selected: 0,
            rail_area: Rect::default(),
            key_form: None,
            wanted: None,
            tabs_area: Rect::default(),
            table_area: Rect::default(),
            effort_col: (0, 0),
            tab_zones: Vec::new(),
            favorites: Vec::new(),
            efforts: std::collections::BTreeMap::new(),
            sort: SortField::Provider,
            descending: false,
            provider_filter: None,
            compare: None,
            compare_scroll: 0,
            note: None,
            live_for: std::collections::BTreeSet::new(),
            loading: std::collections::BTreeSet::new(),
            current: None,
        }
    }

    /// Fill the browser: catalogue + saved preferences. Offline, so opening the
    /// overlay cannot hang on a provider that is down.
    fn reload(&mut self, app: &mut App) {
        let settings = Settings::load(&app.config).ok();
        let stored = crate::connect::stored_provider_keys();

        self.favorites = app
            .config
            .ui
            .as_ref()
            .map(|ui| ui.favorite_models.clone())
            .unwrap_or_default();

        self.current = settings.as_ref().map(|settings| settings.model.clone());

        // The effort the session is actually using belongs to the selected
        // model; keeping it in the map means moving the cursor does not forget
        // what was chosen two rows up.
        if let Some(settings) = &settings
            && let Some(effort) = &settings.reasoning_effort
        {
            self.efforts.insert(settings.model.clone(), effort.clone());
        }

        self.rows = catalogue();
        seed_connectivity(&mut self.rows, &stored, settings.as_ref());
        self.live_for.clear();
        self.loading.clear();

        // Every list this process has already fetched is reused before any
        // request is considered. Reopening the screen is not a reason to ask
        // the provider again.
        self.apply_cached_models(app);

        // The configured provider's list is the first thing the screen wants,
        // because that is the model a turn would use.
        if let Some(settings) = settings.as_ref().filter(|settings| settings.ready()) {
            let provider = settings
                .provider_name
                .clone()
                .unwrap_or_else(|| settings.kind.name().to_string());
            self.begin_fetch(
                app,
                provider,
                settings.kind,
                settings.base_url.clone(),
                settings.api_key.clone(),
            );
        }

        self.rebuild_rail(&stored, settings.as_ref());

        // A key can arrive before this process starts (`mn connect add`) or
        // through `/connect`; opening the browser should still show that
        // provider's real list rather than a rail entry with a catalogue count.
        let ready: Vec<String> = self
            .rail
            .iter()
            .filter(|entry| entry.ready)
            .map(|entry| entry.name.clone())
            .collect();
        for name in ready {
            self.begin_preset_fetch(app, &name, settings.as_ref(), &stored);
        }

        if settings.as_ref().is_none_or(|settings| !settings.ready())
            && !self.rail.iter().any(|entry| entry.ready)
        {
            self.note = Some((
                false,
                "no provider has a key yet — enter on a model connects it here".to_string(),
            ));
        }

        self.apply_filters();
        // The cursor starts on what the session is actually using, not on
        // whichever id sorts first.
        if let Some(current) = self.current.clone() {
            self.focus(&current);
        }
    }

    /// Put every cached provider's rows back before the catalogue is shown.
    /// `replace_live_rows` keeps catalogue metadata for matching ids, so this
    /// is the merge, not a replacement of the screen.
    fn apply_cached_models(&mut self, app: &App) {
        let cached: Vec<(String, Vec<crate::provider::ProviderModel>)> = app
            .model_cache
            .iter()
            .filter(|(_, entry)| !entry.models.is_empty())
            .map(|(provider, entry)| (provider.clone(), entry.models.clone()))
            .collect();
        for (provider, models) in cached {
            self.replace_live_rows(&provider, &models);
            self.live_for.insert(provider);
        }
    }

    /// Fill the rail: every provider this build knows, whether it has a key, how
    /// many of its models are listed, and which one the session is using.
    fn rebuild_rail(
        &mut self,
        stored: &std::collections::BTreeMap<String, String>,
        settings: Option<&Settings>,
    ) {
        let active = settings
            .filter(|settings| settings.ready())
            .and_then(|settings| settings.provider_name.clone());
        self.rail = crate::connect::known_providers()
            .into_iter()
            .map(|info| RailEntry {
                name: info.name.to_string(),
                display: info.display_name.to_string(),
                ready: provider_ready(stored, settings, info.name),
                count: self
                    .rows
                    .iter()
                    .filter(|row| row.provider == info.name)
                    .count(),
                loaded: self.live_for.contains(info.name),
                active: active.as_deref() == Some(info.name),
            })
            .collect();
        // The rail follows the filter when one is set, and otherwise starts on
        // a provider that can actually answer.
        self.rail_selected = self
            .provider_filter
            .as_deref()
            .and_then(|name| self.rail.iter().position(|entry| entry.name == name))
            .or_else(|| self.rail.iter().position(|entry| entry.ready))
            .unwrap_or(0);
    }

    /// Ask one provider for its own list, on a thread, and report to the host.
    ///
    /// The answer arrives in the event loop and is handed back through
    /// `on_models_loaded`, so the draw never waits on an endpoint. A fresh
    /// cached list means no request is started at all.
    fn begin_fetch(
        &mut self,
        app: &mut App,
        provider: String,
        kind: Kind,
        base_url: String,
        key: Option<String>,
    ) {
        let started = app.request_models(provider.clone(), kind, base_url, key);
        if started || app.models_inflight.contains(&provider) {
            self.loading.insert(provider);
        }
    }

    /// Fetch a preset by name, using the config's endpoint when it is the active
    /// one and the stored/environment key otherwise.
    fn begin_preset_fetch(
        &mut self,
        app: &mut App,
        name: &str,
        settings: Option<&Settings>,
        stored: &std::collections::BTreeMap<String, String>,
    ) {
        let Some(info) = crate::connect::known_providers()
            .into_iter()
            .find(|info| info.name == name)
        else {
            return;
        };
        let configured = settings.filter(|settings| {
            settings
                .provider_name
                .as_deref()
                .map(|provider| provider == name)
                .unwrap_or(false)
        });
        let base_url = configured
            .filter(|settings| !settings.base_url.trim().is_empty())
            .map(|settings| settings.base_url.clone())
            .or_else(|| {
                (!info.default_base_url.is_empty()).then(|| info.default_base_url.to_string())
            });
        let Some(base_url) = base_url else {
            return;
        };
        let key = configured
            .and_then(|settings| settings.api_key.clone())
            .or_else(|| stored.get(name).cloned())
            .or_else(|| info.env_key().map(|(key, _)| key));
        self.begin_fetch(app, name.to_string(), info.kind, base_url, key);
    }

    /// Put the cursor on one id, if it is in the current view.
    fn focus(&mut self, id: &str) {
        if let Some(position) = self
            .filtered
            .iter()
            .position(|index| self.rows[*index].id == id)
        {
            self.selected = position;
            self.table.select(Some(position));
        }
    }

    /// Replace one provider's rows with the list it published.
    ///
    /// Only that provider's rows: the catalogue entries for the others describe
    /// providers this screen has not asked, and deleting them would make the
    /// browser lose its content every time a gateway answered.
    fn replace_live_rows(&mut self, provider: &str, models: &[crate::provider::ProviderModel]) {
        let keep = self.selected_id();
        // The catalogue row for the same id is the best metadata available: the
        // models endpoint lists ids, not prices or capabilities. Keeping it
        // means a model does not appear less capable after its real list lands.
        let known: std::collections::BTreeMap<String, ModelRow> = self
            .rows
            .iter()
            .filter(|row| row.provider == provider && !row.live)
            .cloned()
            .map(|row| (row.id.clone(), row))
            .collect();
        let capabilities = memnoth_provider_registry::provider_by_name(provider);
        self.rows.retain(|row| row.provider != provider);
        for model in models {
            let previous = known.get(&model.id);
            let pricing = builtin_price(&model.id).or_else(|| {
                previous.and_then(|row| {
                    row.input_per_mtok
                        .zip(row.output_per_mtok)
                        .map(|(input, output)| crate::provider::Pricing {
                            input_per_mtok: input,
                            output_per_mtok: output,
                        })
                })
            });
            // Same rule as the catalogue: an included allowance is not a
            // per-token price, whatever a live id's family would cost elsewhere.
            let pricing = if memnoth_provider_registry::billing_for(provider)
                == memnoth_provider_registry::Billing::IncludedUsage
            {
                None
            } else {
                pricing
            };
            let mut row = ModelRow {
                id: model.id.clone(),
                // The catalogue's label is prettier; the id is still what the
                // endpoint accepts.
                // A gateway id is not a name: `anthropic/claude-sonnet-5`
                // reads as "Claude Sonnet 5" in the list while the id stays
                // searchable and is printed in full in the detail strip.
                label: previous
                    .map(|row| row.label.clone())
                    .unwrap_or_else(|| pretty_label(&model.id)),
                provider: provider.to_string(),
                context: model
                    .context_window
                    .or_else(|| {
                        previous
                            .map(|row| row.context)
                            .filter(|context| *context > 0)
                    })
                    .or_else(|| memnoth_provider_registry::context_window_for(&model.id))
                    .unwrap_or(0),
                max_output: previous.map(|row| row.max_output).unwrap_or(0),
                input_per_mtok: pricing.map(|price| price.input_per_mtok),
                output_per_mtok: pricing.map(|price| price.output_per_mtok),
                variants: model
                    .reasoning_efforts
                    .clone()
                    .or_else(|| previous.map(|row| row.variants.clone()))
                    .unwrap_or_else(|| variants_for(&model.id, provider)),
                tools: previous.map(|row| row.tools).unwrap_or_else(|| {
                    capabilities.is_some_and(|provider| {
                        provider.has_capability(memnoth_provider_registry::Capability::ToolCalling)
                    })
                }),
                vision: previous.map(|row| row.vision).unwrap_or_else(|| {
                    capabilities.is_some_and(|provider| {
                        provider.has_capability(memnoth_provider_registry::Capability::Vision)
                    })
                }),
                json: previous.map(|row| row.json).unwrap_or(false),
                deprecated: previous.map(|row| row.deprecated).unwrap_or(false),
                live: true,
                connected: true,
                search_fields: Vec::new(),
            };
            row.refresh_search_fields();
            self.rows.push(row);
        }
        self.apply_filters();
        // Rows were replaced underneath the cursor; put it back on the same id,
        // or on the model in use, rather than on whatever now sits at that
        // position.
        let back = keep
            .filter(|id| self.rows.iter().any(|row| row.id == *id))
            .or_else(|| self.current.clone());
        if let Some(id) = back {
            self.focus(&id);
        }
    }

    /// Keep one rail row honest after its live list lands.
    fn sync_rail_entry(&mut self, provider: &str) {
        if let Some(entry) = self.rail.iter_mut().find(|entry| entry.name == provider) {
            entry.count = self
                .rows
                .iter()
                .filter(|row| row.provider == provider)
                .count();
            entry.loaded = self.live_for.contains(provider);
        }
    }

    fn selected_id(&self) -> Option<String> {
        self.row().map(|row| row.id.clone())
    }

    fn apply_filters(&mut self) {
        let needle = self.search.trim().to_ascii_lowercase();
        let mut matched: Vec<(usize, u32)> = Vec::new();

        for (index, row) in self.rows.iter().enumerate() {
            if let Some(score) = self.filter_score(row, self.tab, &needle) {
                matched.push((index, score));
            }
        }

        let rows = &self.rows;
        matched.sort_by(|(left, left_score), (right, right_score)| {
            let (a, b) = (&rows[*left], &rows[*right]);
            // Relevance outranks the column sort while a query is active; a
            // person looking for "sonnet" does not want it sorted by price.
            let relevance = left_score.cmp(right_score);
            if relevance != std::cmp::Ordering::Equal {
                return relevance;
            }
            let order = match self.sort {
                SortField::Provider => a.provider.cmp(&b.provider).then(a.id.cmp(&b.id)),
                SortField::Model => a.id.cmp(&b.id),
                SortField::Context => a.context.cmp(&b.context).then(a.id.cmp(&b.id)),
                SortField::Input => cmp_price(a.input_per_mtok, b.input_per_mtok),
                SortField::Output => cmp_price(a.output_per_mtok, b.output_per_mtok),
            };
            if self.descending {
                order.reverse()
            } else {
                order
            }
        });

        self.filtered = matched.into_iter().map(|(index, _)| index).collect();
        self.selected = self.selected.min(self.filtered.len().saturating_sub(1));
        self.table.select(if self.filtered.is_empty() {
            None
        } else {
            Some(self.selected)
        });
    }

    fn row(&self) -> Option<&ModelRow> {
        self.filtered
            .get(self.selected)
            .map(|index| &self.rows[*index])
    }

    /// Score a row against every active filter. One pass so the ranking and
    /// the tabs cannot disagree about what survived.
    fn filter_score(&self, row: &ModelRow, tab: Tab, needle: &str) -> Option<u32> {
        if let Some(provider) = &self.provider_filter
            && &row.provider != provider
        {
            return None;
        }
        let score = search_score(row, needle)?;
        let in_tab = match tab {
            Tab::All => true,
            Tab::Connected => row.connected,
            Tab::Favorites => self.favorites.iter().any(|id| id == &row.id),
            Tab::Reasoning => !row.variants.is_empty(),
        };
        in_tab.then_some(score)
    }

    /// Whether a row survives the provider, the search and one tab.
    fn keeps(&self, row: &ModelRow, tab: Tab, needle: &str) -> bool {
        self.filter_score(row, tab, needle).is_some()
    }

    /// How many rows a tab holds under the current provider and search. The
    /// tab's own predicate is part of the count, so the number is a promise
    /// about what pressing the tab will show.
    fn tab_count(&self, tab: Tab) -> usize {
        let needle = self.search.trim().to_ascii_lowercase();
        self.rows
            .iter()
            .filter(|row| self.keeps(row, tab, &needle))
            .count()
    }

    /// Effort values that actually apply to a row. The endpoint may not declare
    /// any, but a person can still state them in config with
    /// `provider.reasoning_efforts` for this exact model (or provider-wide, the
    /// legacy shape). The turn path reads that same override, so the browser
    /// and the request must agree.
    fn variants_for_row(&self, row: &ModelRow, app: &App) -> Vec<String> {
        app.config
            .provider
            .as_ref()
            .filter(|section| {
                section
                    .reasoning_efforts_model
                    .as_deref()
                    .is_none_or(|model| model == row.id)
            })
            .and_then(|section| section.reasoning_efforts.clone())
            .filter(|values| !values.is_empty())
            .unwrap_or_else(|| row.variants.clone())
    }

    fn effort(&self, id: &str, variants: &[String]) -> Option<String> {
        if variants.is_empty() {
            return None;
        }
        self.efforts
            .get(id)
            .cloned()
            .filter(|effort| variants.iter().any(|allowed| allowed == effort))
    }

    /// Move the selected row's reasoning effort one level.
    fn cycle_effort(&mut self, app: &App, forward: bool) {
        let Some(row) = self.row().cloned() else {
            return;
        };
        let variants = self.variants_for_row(&row, app);
        if variants.is_empty() {
            self.note = Some((
                false,
                format!(
                    "{} declares no effort levels · set provider.reasoning_efforts with mn config set",
                    row.id
                ),
            ));
            return;
        }
        let current = self
            .effort(&row.id, &variants)
            .and_then(|effort| variants.iter().position(|value| value == &effort));
        let next = match (current, forward) {
            (Some(index), true) => (index + 1) % variants.len(),
            (Some(index), false) => (index + variants.len() - 1) % variants.len(),
            (None, true) => 0,
            (None, false) => variants.len() - 1,
        };
        self.efforts
            .insert(row.id.clone(), variants[next].to_string());
    }

    fn toggle_favorite(&mut self, app: &mut App) {
        let Some(row) = self.row().cloned() else {
            return;
        };
        if let Some(position) = self.favorites.iter().position(|id| id == &row.id) {
            self.favorites.remove(position);
        } else {
            self.favorites.push(row.id.clone());
        }
        let mut config = app.config.clone();
        config
            .ui
            .get_or_insert_with(Default::default)
            .favorite_models = self.favorites.clone();
        match config.save(&app.config_path) {
            Ok(()) => {
                app.config = config;
                let verb = if self.favorites.contains(&row.id) {
                    "favorited"
                } else {
                    "unfavorited"
                };
                self.note = Some((true, format!("{verb} {}", row.id)));
            }
            Err(error) => self.note = Some((false, format!("cannot save favorites: {error:#}"))),
        }
        self.apply_filters();
    }

    /// Make the selected model the session's model.
    ///
    /// Everything not being changed is carried over from the config that was
    /// read: `max_tokens`, explicit rates, `base_url`. Switching families also
    /// switches the wire shape and the preset, because a Claude id on an OpenAI
    /// endpoint is a 404, not a preference.
    ///
    /// `persist` separates the two workflows that used to be one: Enter saves
    /// the choice as the default, Shift+Enter tries a model for this session
    /// without rewriting what the next launch will use.
    fn commit_selection(&mut self, app: &mut App, persist: bool) {
        let Some(row) = self.row().cloned() else {
            return;
        };
        // A model on a provider with no key cannot answer a turn. Writing it
        // anyway looked like a switch and failed on the next message, which
        // reads as a model problem instead of a missing connection.
        //
        // The person has already chosen a model, so the key is asked for here
        // and the choice is remembered: sending them to another screen to
        // connect, and then back to pick the same row again, is the friction
        // this avoids.
        if !row.connected {
            self.key_form = Some(KeyForm::new(
                row.provider.clone(),
                display_name(&row.provider),
            ));
            self.wanted = Some(row.id.clone());
            self.note = Some((
                false,
                format!(
                    "{} has no key yet — paste one to use {}",
                    row.provider, row.id
                ),
            ));
            return;
        }
        let mut section = app.config.provider.clone().unwrap_or_default();
        let target = kind_of(&row.provider);
        let family_changed = section
            .kind
            .as_deref()
            .map(|kind| !kind.eq_ignore_ascii_case(target.name()))
            .unwrap_or(true)
            || section
                .name
                .as_deref()
                .map(|name| name != row.provider)
                .unwrap_or(true);

        section.kind = Some(target.name().to_string());
        section.name = Some(row.provider.clone());
        section.model = Some(row.id.clone());
        let variants = self.variants_for_row(&row, app);
        section.reasoning_effort = self.effort(&row.id, &variants);
        if variants.is_empty() {
            section.reasoning_efforts = None;
            section.reasoning_efforts_model = None;
        } else {
            section.reasoning_efforts = Some(variants);
            section.reasoning_efforts_model = Some(row.id.clone());
        }
        let context_override_active = section.context_window.is_some()
            && section
                .context_window_model
                .as_deref()
                .is_none_or(|model| model == row.id);
        let selected_context_window = if context_override_active {
            section.context_window.map(u64::from)
        } else {
            (row.context > 0).then_some(u64::from(row.context))
        };

        if family_changed {
            section.base_url = Some(base_url_for(&row.provider, target));
            // An explicit rate is a statement about the old model; carrying it
            // to a new one would price Sonnet at GPT rates.
            section.input_per_mtok = None;
            section.output_per_mtok = None;
        }

        let effort = section.reasoning_effort.clone();
        let mut config = app.config.clone();
        config.provider = Some(section);
        if persist {
            match config.save(&app.config_path) {
                Ok(()) => app.config = config,
                Err(error) => {
                    self.note = Some((false, format!("cannot save the model: {error:#}")));
                    return;
                }
            }
        } else {
            // The turn path reads `app.config`, so the choice is in force now;
            // the file is untouched, so a restart goes back to the default.
            app.config = config;
        }
        app.model = row.id.clone();
        app.reasoning_effort = effort.clone();
        if app.context_model != row.id || !app.context_provider.eq_ignore_ascii_case(&row.provider)
        {
            app.context_window_used = None;
        }
        app.context_model = row.id.clone();
        app.context_provider = row.provider.clone();
        app.context_window_override_active = context_override_active;
        app.context_window_size = selected_context_window;
        self.current = Some(row.id.clone());
        let effort = effort
            .map(|effort| format!(" · reasoning {effort}"))
            .unwrap_or_default();
        self.note = Some((
            true,
            if persist {
                format!("{} · {}{} — active now", row.id, row.provider, effort)
            } else {
                format!(
                    "{} · {}{} — this session only; enter makes it the default",
                    row.id, row.provider, effort
                )
            },
        ));
    }

    /// Enter: use it, and make it the default for new sessions.
    fn apply_selection(&mut self, app: &mut App) {
        self.commit_selection(app, true);
    }

    /// Shift+Enter: use it now, leave the stored default alone.
    fn apply_selection_session(&mut self, app: &mut App) {
        self.commit_selection(app, false);
    }

    /// Ask the provider the person is looking at for its list again.
    ///
    /// The target is the filtered provider first, then the rail selection, then
    /// the configured provider. It used to always mean "configured", so
    /// filtering to Kilo and pressing alt+r refreshed Anthropic.
    fn refresh_live(&mut self, app: &mut App) {
        let settings = Settings::load(&app.config).ok();
        let stored = crate::connect::stored_provider_keys();
        let preferred = self
            .provider_filter
            .clone()
            .or_else(|| {
                (self.focus == FocusZone::Rail)
                    .then(|| {
                        self.rail
                            .get(self.rail_selected)
                            .map(|entry| entry.name.clone())
                    })
                    .flatten()
            })
            .filter(|name| {
                self.rail
                    .iter()
                    .any(|entry| &entry.name == name && entry.ready)
            });

        if let Some(name) = preferred {
            app.invalidate_models(&name);
            self.begin_preset_fetch(app, &name, settings.as_ref(), &stored);
            self.note = Some((true, format!("asking {name} for its models…")));
            return;
        }

        let Some(settings) = settings.filter(|settings| settings.ready()) else {
            self.note = Some((
                false,
                "no provider has a key yet — open /connect to add one".to_string(),
            ));
            return;
        };
        let provider = settings
            .provider_name
            .clone()
            .unwrap_or_else(|| settings.kind.name().to_string());
        app.invalidate_models(&provider);
        self.begin_fetch(
            app,
            provider.clone(),
            settings.kind,
            settings.base_url.clone(),
            settings.api_key.clone(),
        );
        self.note = Some((true, format!("asking {provider} for its models…")));
    }

    /// The rail's drawn order: providers that can answer first, then the ones
    /// that need a key. Everything that walks the rail uses this, so arrows and
    /// clicks cannot disagree with the rows on screen.
    fn rail_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.rail.len()).collect();
        order.sort_by_key(|index| !self.rail[*index].ready);
        order
    }

    /// Move the rail selection, clamped to the ends, in drawn order.
    fn rail_by(&mut self, delta: isize) {
        if self.rail.is_empty() {
            return;
        }
        let order = self.rail_order();
        let position = order
            .iter()
            .position(|index| *index == self.rail_selected)
            .unwrap_or(0) as isize;
        let last = order.len().saturating_sub(1) as isize;
        let next = (position + delta).clamp(0, last) as usize;
        self.rail_selected = order[next];
    }

    /// Enter on the rail: narrow the list to that provider, and ask for its key
    /// when it has none.
    ///
    /// Same two outcomes Enter has everywhere else on this screen — use what is
    /// highlighted, or make it usable — in the order the rail can do them.
    fn enter_rail(&mut self, app: &mut App) {
        let Some(entry) = self.rail.get(self.rail_selected).cloned() else {
            return;
        };
        self.provider_filter = Some(entry.name.clone());
        self.apply_filters();
        if entry.ready {
            self.focus = FocusZone::Table;
            if !entry.loaded || !app.models_are_fresh(&entry.name) {
                let settings = Settings::load(&app.config).ok();
                let stored = crate::connect::stored_provider_keys();
                self.begin_preset_fetch(app, &entry.name, settings.as_ref(), &stored);
            }
            self.note = Some(if self.loading.contains(&entry.name) {
                (true, format!("{} · asking for its models…", entry.display))
            } else {
                (
                    true,
                    format!("{} · {} models listed", entry.display, entry.count),
                )
            });
            return;
        }
        // A provider with no key is the one thing the rail can fix itself.
        self.key_form = Some(KeyForm::new(entry.name, entry.display.clone()));
        self.wanted = None;
        self.focus = FocusZone::Table;
        self.note = Some((
            false,
            format!("{} has no key yet — paste one", entry.display),
        ));
    }

    /// The rail: one line per provider, connected first, then the ones that
    /// still need a key.
    ///
    /// Counts appear only once a provider's own list has landed. The old `?`
    /// for an unknown count read as a help icon beside every name, which is
    /// the opposite of what it meant.
    fn render_rail(&self, frame: &mut Frame, area: Rect) {
        if area.width < 12 || area.height == 0 {
            return;
        }
        let t = tokens();
        let focused = self.focus == FocusZone::Rail;
        // A quiet column heading instead of a wrapping border: it lines up with
        // the model table's header, and the entries begin one row under it.
        let mut lines: Vec<Line> = vec![Line::from(Span::styled(
            "providers",
            Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
        ))];
        for index in self.rail_order() {
            let entry = &self.rail[index];
            let selected = index == self.rail_selected;
            let style = if selected && focused {
                selected_ink()
            } else if selected {
                Style::default().fg(t.text).add_modifier(Modifier::BOLD)
            } else if entry.ready {
                Style::default().fg(t.text)
            } else {
                Style::default().fg(t.muted)
            };
            let count = if self.loading.contains(&entry.name) {
                "…".to_string()
            } else if entry.loaded {
                entry.count.to_string()
            } else {
                String::new()
            };
            // Reserve the count's own cells so it sits flush with the rail's
            // right edge instead of being clipped away.
            let room = (area.width as usize).saturating_sub(5 + count.chars().count());
            lines.push(Line::from(vec![
                // The active provider is marked even when it is not the
                // highlighted row: those are two different facts.
                Span::styled(
                    if entry.active { "★ " } else { "  " },
                    Style::default().fg(t.accent),
                ),
                Span::styled(
                    if entry.ready { "● " } else { "○ " },
                    Style::default().fg(if entry.ready { t.success } else { t.warning }),
                ),
                Span::styled(
                    format!("{:<room$}", ellipsize(short_display(&entry.display), room)),
                    style,
                ),
                Span::styled(
                    if count.is_empty() {
                        String::new()
                    } else {
                        format!(" {count}")
                    },
                    Style::default().fg(t.muted),
                ),
            ]));
        }
        // A blank rail still says why it is blank.
        if self.rail.is_empty() {
            lines.push(Line::from(Span::styled(
                "no providers in this build",
                Style::default().fg(t.muted),
            )));
        }
        frame.render_widget(Paragraph::new(lines), area);
    }

    /// One tab either way, wrapping. The tab change resets the row cursor,
    /// because the list the arrows land on is a different list.
    fn cycle_tab(&mut self, forward: bool) {
        self.tab = match (self.tab, forward) {
            (Tab::All, true) => Tab::Connected,
            (Tab::Connected, true) => Tab::Favorites,
            (Tab::Favorites, true) => Tab::Reasoning,
            (Tab::Reasoning, true) => Tab::All,
            (Tab::All, false) => Tab::Reasoning,
            (Tab::Connected, false) => Tab::All,
            (Tab::Favorites, false) => Tab::Connected,
            (Tab::Reasoning, false) => Tab::Favorites,
        };
        self.selected = 0;
        self.apply_filters();
    }

    /// A touchpad flick is a scroll: three rows, not a page, because the
    /// wheel streams events and a page per event overshoots every shelf.
    fn wheel(&mut self, up: bool) {
        if self.focus == FocusZone::Tabs {
            self.cycle_tab(!up);
            return;
        }
        self.move_by(if up { -3 } else { 3 });
    }

    fn move_by(&mut self, delta: isize) {
        if self.filtered.is_empty() {
            return;
        }
        let last = self.filtered.len() - 1;
        self.selected = if delta < 0 {
            self.selected.saturating_sub(delta.unsigned_abs())
        } else {
            self.selected.saturating_add(delta as usize).min(last)
        };
        self.table.select(Some(self.selected));
    }

    /// The compare popup's key grammar, while it is up: Esc/`i`/`q` dismiss
    /// it (and only the popup), arrows scroll its lines, and every other key
    /// is consumed without acting on the table behind it. Returns true when
    /// the popup owned the key.
    fn handle_compare_key(&mut self, key: &KeyEvent) -> bool {
        if self.compare.is_none() {
            return false;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('i' | 'q') => {
                self.compare = None;
                self.compare_scroll = 0;
            }
            KeyCode::Up => {
                self.compare_scroll = self.compare_scroll.saturating_sub(1);
            }
            KeyCode::Down => {
                self.compare_scroll = self.compare_scroll.saturating_add(1);
            }
            KeyCode::PageUp => {
                self.compare_scroll = self.compare_scroll.saturating_sub(5);
            }
            KeyCode::PageDown => {
                self.compare_scroll = self.compare_scroll.saturating_add(5);
            }
            _ => {}
        }
        true
    }

    /// The status row. Drawn every frame so the table above it never moves.
    fn status(&self, width: u16) -> Line<'static> {
        let t = tokens();
        let room = (width as usize).saturating_sub(2);
        // Semantic roles, not decoration: success for a saved note, error for a
        // refusal, warning for "nothing matched", muted for an idle status row.
        // The glyphs (✓, ✗, ›) carry the meaning when colour is stripped.
        let (marker, color, text) = match &self.note {
            Some((true, text)) => ("✓", t.success, text.clone()),
            Some((false, text)) => ("✗", t.error, text.clone()),
            None if self.filtered.is_empty() => (
                "›",
                t.warning,
                "nothing matches — esc clears the search, then the provider".to_string(),
            ),
            None => (" ", t.muted, String::new()),
        };
        Line::from(vec![
            Span::styled(format!("{marker} "), Style::default().fg(color)),
            Span::styled(ellipsize(&text, room), Style::default().fg(color)),
        ])
    }

    /// The hint row: one line, always present, ellipsized rather than wrapped.
    fn hints(&self) -> &'static str {
        if self.key_form.is_some() {
            return "enter save · esc cancel";
        }
        match self.focus {
            FocusZone::Tabs => "←→ tab · ↓ models · tab rail · esc close",
            FocusZone::Rail => "↑↓ provider · enter filter · tab models · esc close",
            FocusZone::Table => "enter use · ←→ effort · alt+c compare · alt+s sort · esc close",
        }
    }
}

impl Default for ModelsOverlay {
    fn default() -> Self {
        Self::new()
    }
}

fn cmp_price(left: Option<f64>, right: Option<f64>) -> std::cmp::Ordering {
    match (left, right) {
        (Some(left), Some(right)) => left
            .partial_cmp(&right)
            .unwrap_or(std::cmp::Ordering::Equal),
        // Unpriced sorts last either way, and never looks like "free".
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// The wire shape a provider preset speaks.
fn kind_of(provider: &str) -> Kind {
    crate::connect::known_providers()
        .iter()
        .find(|info| info.name == provider)
        .map(|info| info.kind)
        .unwrap_or(Kind::OpenAi)
}

/// The endpoint a preset lives at.
fn base_url_for(provider: &str, kind: Kind) -> String {
    crate::connect::known_providers()
        .iter()
        .find(|info| info.name == provider)
        .map(|info| info.default_base_url)
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| kind.default_base_url())
        .to_string()
}

/// Whether a turn could run on this provider right now.
///
/// The same precedence the request path uses: a stored preset key, the account
/// token for Memnoth, then the provider's own environment variable, then the
/// resolved settings for the provider this session is already pointed at.
/// What the rail and the key prompt call a provider. The id is the fallback: a
/// provider this build does not preset still has one.
fn display_name(provider: &str) -> String {
    crate::connect::known_providers()
        .into_iter()
        .find(|info| info.name == provider)
        .map(|info| info.display_name.to_string())
        .unwrap_or_else(|| provider.to_string())
}

fn provider_ready(
    stored: &std::collections::BTreeMap<String, String>,
    settings: Option<&Settings>,
    provider: &str,
) -> bool {
    // The preset's own environment variable is what the turn path reads, so it
    // is what the rail reads. Kilo accepts a second spelling; the helper knows
    // both rather than this screen inventing a third rule.
    if let Some(info) = crate::connect::known_providers()
        .into_iter()
        .find(|info| info.name == provider)
        && (info.env_key().is_some() || stored.contains_key(info.name))
    {
        return true;
    }

    let Some(settings) = settings.filter(|settings| settings.ready()) else {
        return false;
    };
    if settings.kind == Kind::Memnoth && provider == "memnoth" {
        return true;
    }
    settings.kind == kind_of(provider)
        && settings
            .provider_name
            .as_deref()
            .map(|name| name == provider)
            .unwrap_or(true)
        && settings.api_key.is_some()
}

/// Fill `connected` once per provider, not once per row. The caller hands in one
/// credential snapshot, so this is pure bookkeeping rather than a keyring call
/// per row.
fn seed_connectivity(
    rows: &mut [ModelRow],
    stored: &std::collections::BTreeMap<String, String>,
    settings: Option<&Settings>,
) {
    let mut cache: std::collections::BTreeMap<String, bool> = std::collections::BTreeMap::new();
    for row in rows.iter_mut() {
        let ready = *cache
            .entry(row.provider.clone())
            .or_insert_with(|| provider_ready(stored, settings, &row.provider));
        row.connected = ready;
    }
}

fn format_context(tokens: u32) -> String {
    match tokens {
        0 => "—".to_string(),
        tokens if tokens >= 1_000_000 => format!("{}M", tokens / 1_000_000),
        tokens if tokens >= 1_000 => format!("{}k", tokens / 1_000),
        tokens => tokens.to_string(),
    }
}

fn format_price(price: Option<f64>) -> String {
    match price {
        // `3` and `15` read as money per Mtok; `3.0 / 15.0` reads as a float
        // that escaped a debugger.
        Some(price) if price.fract().abs() < f64::EPSILON => format!("{price:.0}"),
        Some(price) => format!("{price:.2}"),
        None => "—".to_string(),
    }
}

/// Selected-row ink: accent foreground and weight, never a background fill or
/// an underline. The `▸` symbol and the bold word carry the selection even when
/// NO_COLOR resets every token; a rule under the row only made long ids harder
/// to read.
fn selected_ink() -> Style {
    Style::default()
        .fg(tokens().accent)
        .add_modifier(Modifier::BOLD)
}

/// A gateway id as a name: the segment after the last `/`, hyphens as spaces,
/// words capitalised, acronyms kept upper. The raw id stays searchable and is
/// printed in the detail strip, so nothing is lost by prettifying.
fn pretty_label(id: &str) -> String {
    let tail = id.rsplit('/').next().unwrap_or(id);
    let mut out = String::new();
    for token in tail.split(['-', '_']).filter(|token| !token.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        let word = if token.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
            token.to_string()
        } else if matches!(token, "gpt" | "ai" | "llm" | "vl" | "fa") {
            token.to_ascii_uppercase()
        } else if let Some(brand) = match token {
            // A vendor's own spelling is part of its name; "Deepseek" in a
            // picker looks like a typo of the product it is listing.
            "deepseek" => Some("DeepSeek"),
            "openai" => Some("OpenAI"),
            "mistralai" => Some("Mistral AI"),
            "llama" => Some("Llama"),
            "qwen" => Some("Qwen"),
            _ => None,
        } {
            brand.to_string()
        } else {
            let mut chars = token.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        };
        out.push_str(&word);
    }
    if out.is_empty() { id.to_string() } else { out }
}

/// A provider name without its parenthetical, for a 24-column rail:
/// `Google (Vertex AI)` is `Google` there, and the full name is still what the
/// header and the detail strip print.
fn short_display(display: &str) -> &str {
    display.split(" (").next().unwrap_or(display)
}

/// The columns one table width can afford.
///
/// Rather than asking for every column and letting ratatui squeeze them — the
/// cause of a real header reading `pr ct $in $o re st` — the plan drops
/// optional columns in priority order (context, then price, then effort) and
/// guarantees the name at least 18 cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Columns {
    mark: u16,
    name: u16,
    context: Option<u16>,
    price: Option<u16>,
    effort: Option<u16>,
    status: u16,
}

fn column_plan(width: u16) -> Columns {
    // Two borders and the ▸ gutter are not available to cells.
    let available = width.saturating_sub(4);
    // The mark column carries two glyphs in their own sub-columns (saved
    // star, in-use dot), so it is two cells wide.
    let mark = 2;
    // Under 44 columns the status column shrinks to its glyph: a nine-cell
    // word column is what squeezed the name out at narrow widths.
    let status = if width < 44 { 2 } else { 9 };
    let context = 6;
    let price = 12;
    let effort = 8;
    let minimum_name = 18;
    let mut fixed = mark + status;
    let mut plan = Columns {
        mark,
        name: 0,
        context: None,
        price: None,
        effort: None,
        status,
    };
    if available >= fixed + minimum_name + context {
        plan.context = Some(context);
        fixed += context;
    }
    if available >= fixed + minimum_name + price {
        plan.price = Some(price);
        fixed += price;
    }
    if available >= fixed + minimum_name + effort {
        plan.effort = Some(effort);
        fixed += effort;
    }
    // The plan never exceeds the pane: below the name minimum the name
    // gives way (to zero on a degenerate width) rather than the total
    // running past the cells the terminal actually has.
    plan.name = available.saturating_sub(fixed);
    plan
}

impl Overlay for ModelsOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Models
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.focus = FocusZone::Table;
        self.compare = None;
        self.note = None;
    }

    fn on_open(&mut self, app: &mut App) {
        self.reload(app);
    }

    fn on_models_loaded(&mut self, result: &ModelsLoaded) {
        // Any finished request can update the rows: a list fetched by startup
        // metadata discovery is just as real as one this screen asked for.
        self.loading.remove(&result.provider);
        match &result.error {
            None => {
                self.replace_live_rows(&result.provider, &result.models);
                self.live_for.insert(result.provider.clone());
                self.sync_rail_entry(&result.provider);
                self.note = Some((
                    true,
                    format!(
                        "{} models listed by {} — enter uses one",
                        result.models.len(),
                        result.provider
                    ),
                ));
            }
            Some(error) => {
                self.sync_rail_entry(&result.provider);
                self.note = Some((
                    false,
                    format!(
                        "{} did not list its models ({error}) — showing the last known list",
                        result.provider
                    ),
                ));
            }
        }
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }

        // A popup owns its dismissal, so the key that closes it cannot also act
        // on the row behind it — and no other key dismisses it either.
        if self.handle_compare_key(&key) {
            return OverlayAction::None;
        }

        // The key field owns the keyboard while it is open: a character typed
        // for a key must never also land in the search behind it.
        if let Some(mut form) = self.key_form.take() {
            match form.handle_key(key) {
                KeyInput::Edit => self.key_form = Some(form),
                KeyInput::Cancelled => {
                    self.wanted = None;
                    self.note = Some((false, "key not set — nothing stored".to_string()));
                }
                KeyInput::Empty => {
                    self.note = Some((false, "empty key — nothing stored".to_string()));
                    self.key_form = Some(form);
                }
                KeyInput::Failed(error) => {
                    self.note = Some((false, error));
                    self.key_form = Some(form);
                }
                KeyInput::Stored => {
                    let provider = form.provider().to_string();
                    let display = form.display().to_string();
                    // The key makes a different catalogue visible, so the old
                    // list is not evidence any more. Invalidate and ask for the
                    // provider that was just connected, not the configured one:
                    // this is the step that used to require a restart.
                    app.invalidate_models(&provider);
                    app.request_provider_models(&provider, true);
                    // Re-read connectivity from the credential store before
                    // anything else: the row this key was for has to stop
                    // saying "no key" before it is used.
                    self.reload(app);
                    self.provider_filter = Some(provider);
                    self.apply_filters();
                    match self.wanted.take() {
                        Some(id) => {
                            self.focus(&id);
                            self.apply_selection(app);
                        }
                        None if self
                            .provider_filter
                            .as_ref()
                            .is_some_and(|provider| self.loading.contains(provider)) =>
                        {
                            self.note = Some((
                                true,
                                format!("key stored for {display} — loading its models…"),
                            ));
                        }
                        None => {
                            self.note =
                                Some((true, format!("key stored for {display} — enter uses one")));
                        }
                    }
                }
            }
            return OverlayAction::None;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc if self.focus == FocusZone::Rail => self.focus = FocusZone::Table,
            KeyCode::Esc => {
                // Esc peels one layer at a time: search, then provider, then
                // the screen. A narrowing surface whose filter cannot be
                // undone by the cancel key is a trap.
                if !self.search.is_empty() {
                    self.search.clear();
                    self.apply_filters();
                } else if self.provider_filter.is_some() {
                    self.provider_filter = None;
                    self.apply_filters();
                } else {
                    return OverlayAction::Close;
                }
            }
            KeyCode::Backspace if !alt => {
                self.search.pop();
                self.apply_filters();
            }
            // Tab walks the three zones the arrows belong to. The rail joins
            // the loop when it is drawn, and is skipped when the terminal is
            // too narrow to show it.
            KeyCode::Tab | KeyCode::BackTab => {
                let forward = key.code == KeyCode::Tab;
                let rail = self.rail_area.width > 0;
                self.focus = match (self.focus, forward) {
                    (FocusZone::Tabs, true) if rail => FocusZone::Rail,
                    (FocusZone::Tabs, true) => FocusZone::Table,
                    (FocusZone::Rail, true) => FocusZone::Table,
                    (FocusZone::Table, true) => FocusZone::Tabs,
                    (FocusZone::Tabs, false) => FocusZone::Table,
                    (FocusZone::Table, false) if rail => FocusZone::Rail,
                    (FocusZone::Table, false) => FocusZone::Tabs,
                    (FocusZone::Rail, false) => FocusZone::Tabs,
                };
            }
            KeyCode::Up => match self.focus {
                // Up past the first model reaches the tab bar; the grid is one
                // surface, not two screens stacked.
                FocusZone::Table if self.selected == 0 => self.focus = FocusZone::Tabs,
                FocusZone::Table => self.move_by(-1),
                FocusZone::Tabs => self.cycle_tab(false),
                FocusZone::Rail => self.rail_by(-1),
            },
            KeyCode::Down => match self.focus {
                FocusZone::Tabs => self.focus = FocusZone::Table,
                FocusZone::Table => self.move_by(1),
                FocusZone::Rail => self.rail_by(1),
            },
            KeyCode::PageUp => {
                if self.focus == FocusZone::Table {
                    self.move_by(-10);
                } else {
                    self.cycle_tab(false);
                }
            }
            KeyCode::PageDown => {
                if self.focus == FocusZone::Table {
                    self.move_by(10);
                } else {
                    self.cycle_tab(true);
                }
            }
            KeyCode::Home => {
                self.selected = 0;
                self.table.select(Some(0));
            }
            KeyCode::End => {
                self.selected = self.filtered.len().saturating_sub(1);
                self.table.select(Some(self.selected));
            }
            // The horizontal arrows belong to the focused zone: tabs on the
            // tab bar, reasoning effort on a model row. The visual difference
            // is in the render, not in a mode the person has to remember.
            KeyCode::Left => match self.focus {
                FocusZone::Tabs => self.cycle_tab(false),
                FocusZone::Table => self.cycle_effort(app, false),
                FocusZone::Rail => self.rail_by(-1),
            },
            KeyCode::Right => match self.focus {
                FocusZone::Tabs => self.cycle_tab(true),
                FocusZone::Table => self.cycle_effort(app, true),
                FocusZone::Rail => self.rail_by(1),
            },
            // Enter makes it the default. Shift+Enter tries it for this session
            // only, so an experiment never has to become a stored preference.
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.apply_selection_session(app)
            }
            KeyCode::Enter => match self.focus {
                FocusZone::Rail => self.enter_rail(app),
                _ => self.apply_selection(app),
            },
            // Typing searches, so the one-letter actions moved behind alt:
            // the letters they used to take are the letters of the models.
            KeyCode::Char(ch) if alt => match ch.to_ascii_lowercase() {
                'f' => self.toggle_favorite(app),
                'c' => {
                    self.compare = Some(self.selected);
                    self.compare_scroll = 0;
                }
                's' => {
                    self.sort = self.sort.next();
                    self.apply_filters();
                }
                'r' => self.refresh_live(app),
                // `p` cannot be bare — typing searches — so the rail is a
                // modifier away, like every other action here.
                'p' => {
                    // A hidden rail cannot take the arrows; on a narrow screen
                    // the key says so in the status row rather than focusing
                    // a ghost or doing nothing invisibly.
                    if self.rail_area.width > 0 {
                        self.focus = if self.focus == FocusZone::Rail {
                            FocusZone::Table
                        } else {
                            FocusZone::Rail
                        };
                    } else {
                        self.note = Some((
                            false,
                            "provider rail hidden — widen the window to 76+ columns".to_string(),
                        ));
                    }
                }
                '0' => {
                    self.provider_filter = None;
                    self.apply_filters();
                }
                _ => {}
            },
            KeyCode::Char('s') if ctrl => {
                self.descending = !self.descending;
                self.apply_filters();
            }
            // A saved model is one keystroke, not an alt chord: ctrl+f is the
            // key the rest of the screen already taught for "keep this".
            KeyCode::Char('f') if ctrl => self.toggle_favorite(app),
            KeyCode::Char('r') if ctrl => self.refresh_live(app),
            // Everything else types: the search is on from the moment the
            // screen opens, so finding a model never needs a prefix key.
            KeyCode::Char(ch) if !ctrl && !alt => {
                self.search.push(ch);
                self.apply_filters();
            }
            _ => {}
        }
        OverlayAction::None
    }

    /// A pasted query is a search, not a set of key presses — unless a key
    /// field is open, which is what a paste is usually for.
    fn handle_paste(&mut self, text: &str) -> bool {
        if let Some(form) = self.key_form.as_mut() {
            form.paste(text);
            return true;
        }
        self.search
            .extend(text.chars().filter(|ch| !ch.is_control()));
        self.apply_filters();
        true
    }

    /// Clicks and the wheel. Tabs are four equal quarters of their bar; a
    /// model row selects, a second click on the selected row uses it, and
    /// the reasoning column steps the effort. Every region the render drew
    /// is clickable, because a row that looks like a button and is not one
    /// is a lie.
    fn handle_mouse(&mut self, mouse: MouseEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        let position = mouse.column;
        let row = mouse.row;
        match mouse.kind {
            MouseEventKind::ScrollUp => self.wheel(true),
            MouseEventKind::ScrollDown => self.wheel(false),
            MouseEventKind::Down(MouseButton::Left) => {
                if self.rail_area.contains(Position::new(position, row)) {
                    // One line per provider, under the rail's heading, in the
                    // order the rail draws — not the order it stores.
                    let first = self.rail_area.y.saturating_add(1);
                    if row >= first {
                        let drawn = (row - first) as usize;
                        if let Some(&index) = self.rail_order().get(drawn) {
                            self.rail_selected = index;
                            self.focus = FocusZone::Rail;
                            self.enter_rail(app);
                        }
                    }
                } else if self.tabs_area.contains(Position::new(position, row)) {
                    let picked = self
                        .tab_zones
                        .iter()
                        .find(|(start, end, _)| position >= *start && position < *end)
                        .map(|(_, _, tab)| *tab);
                    if let Some(tab) = picked
                        && tab != self.tab
                    {
                        self.tab = tab;
                        self.selected = 0;
                        self.apply_filters();
                    }
                    self.focus = FocusZone::Tabs;
                } else if self.table_area.contains(Position::new(position, row)) {
                    // First content row is under the one-line header, and each
                    // model is two airy lines (label, then muted secondary).
                    let first = self.table_area.y.saturating_add(1);
                    if row >= first {
                        let offset = ((row - first) / 2) as usize;
                        let target = self.table.offset() + offset;
                        if target < self.filtered.len() {
                            let in_effort =
                                position >= self.effort_col.0 && position < self.effort_col.1;
                            if in_effort && target == self.selected {
                                self.cycle_effort(app, true);
                            } else if in_effort && target != self.selected {
                                self.selected = target;
                                self.table.select(Some(target));
                                self.cycle_effort(app, true);
                            } else if target == self.selected {
                                self.apply_selection(app);
                            } else {
                                self.selected = target;
                                self.table.select(Some(target));
                            }
                            self.focus = FocusZone::Table;
                        }
                    }
                }
            }
            _ => {}
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        if !self.visible {
            return;
        }
        let t = tokens();
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);

        // Seven bands, with the two that must not move pinned to the foot:
        // a provider reply or a note never shoves the list under the cursor.
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1), // identity
                Constraint::Length(1), // tabs
                Constraint::Length(1), // search
                Constraint::Min(7),    // rail + models
                Constraint::Length(2), // detail strip
                Constraint::Length(1), // note
                Constraint::Length(1), // hints
            ])
            .split(area);

        // ── Identity: scope and source, and what a turn would use ──────────
        // One line. The provider name and the count used to appear four times
        // (tab box title, search caption, table title, note); they are one fact
        // and are now said once.
        let scope = self
            .provider_filter
            .as_ref()
            .map(|provider| display_name(provider))
            .unwrap_or_else(|| "all providers".to_string());
        let asking = self
            .provider_filter
            .as_ref()
            .is_some_and(|provider| self.loading.contains(provider));
        let source = if asking {
            "asking…".to_string()
        } else if self
            .provider_filter
            .as_ref()
            .is_some_and(|provider| self.live_for.contains(provider))
        {
            format!("{} listed", self.filtered.len())
        } else if self.live_for.is_empty() {
            "built-in list".to_string()
        } else {
            format!("{} live", self.live_for.len())
        };
        let current = self
            .current
            .as_ref()
            .and_then(|id| self.rows.iter().find(|row| &row.id == id))
            .map(|row| row.label.clone())
            .unwrap_or_else(|| "no model".to_string());
        let right = format!("● {current}");
        let right_width = (right.chars().count() as u16).min(chunks[0].width / 2);
        let head = Layout::horizontal([Constraint::Min(0), Constraint::Length(right_width)])
            .split(chunks[0]);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    "models",
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("   {scope}"), Style::default().fg(t.text)),
                Span::styled(format!("   ·   {source}"), Style::default().fg(t.muted)),
            ])),
            head[0],
        );
        let chip_color = if self.current.is_some() {
            t.success
        } else {
            t.muted
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                ellipsize(&right, right_width as usize),
                Style::default().fg(chip_color),
            )))
            .alignment(ratatui::layout::Alignment::Right),
            head[1],
        );

        // ── Tabs: every filter on one line, each with its count ───────────
        // The count answers the question before the tab is visited: an empty
        // saved list says so without being opened.
        let mut tab_line: Vec<Span> = Vec::new();
        self.tab_zones.clear();
        let mut x = chunks[1].x;
        for (at, tab) in [Tab::All, Tab::Connected, Tab::Favorites, Tab::Reasoning]
            .into_iter()
            .enumerate()
        {
            if at > 0 {
                tab_line.push(Span::raw("   "));
                x = x.saturating_add(3);
            }
            let label = tab.label();
            let count = self.tab_count(tab).to_string();
            let width = (label.chars().count() + 1 + count.chars().count()) as u16;
            self.tab_zones.push((x, x.saturating_add(width), tab));
            x = x.saturating_add(width);
            let active = tab == self.tab;
            let style = if active {
                Style::default()
                    .fg(t.accent)
                    .add_modifier(Modifier::BOLD)
                    .add_modifier(Modifier::UNDERLINED)
            } else {
                Style::default().fg(t.muted)
            };
            tab_line.push(Span::styled(label, style));
            tab_line.push(Span::styled(" ", style));
            tab_line.push(Span::styled(count, style));
        }
        self.tabs_area = chunks[1];
        frame.render_widget(Paragraph::new(Line::from(tab_line)), chunks[1]);

        // ── Search: typing filters from the first keystroke ────────────────
        // The sort is the only caption the identity line does not already
        // carry, so it is the only one here, right-aligned.
        let sort = format!(
            "sort {} {}",
            self.sort.label(),
            if self.descending { "▼" } else { "▲" }
        );
        let sort_width = (sort.chars().count() as u16).min(chunks[2].width / 2);
        let search_rows = Layout::horizontal([Constraint::Min(0), Constraint::Length(sort_width)])
            .split(chunks[2]);
        let search_line = if self.search.is_empty() {
            Line::from(vec![
                Span::styled("/ ", Style::default().fg(t.accent)),
                Span::styled("type to search", Style::default().fg(t.muted)),
            ])
        } else {
            Line::from(vec![
                Span::styled("/ ", Style::default().fg(t.accent)),
                Span::styled(self.search.clone(), Style::default().fg(t.text)),
            ])
        };
        frame.render_widget(Paragraph::new(search_line), search_rows[0]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                ellipsize(&sort, sort_width as usize),
                Style::default().fg(t.muted),
            )))
            .alignment(ratatui::layout::Alignment::Right),
            search_rows[1],
        );
        // A real caret in the field, not a block glyph that cannot be typed
        // over: ratatui places the terminal's own cursor.
        if chunks[2].width > 0 {
            let prefix = "/ ".chars().count() as u16;
            let typed = self.search.chars().count() as u16;
            let x =
                (chunks[2].x + prefix + typed).min(chunks[2].x + chunks[2].width.saturating_sub(1));
            frame.set_cursor_position(Position::new(x, chunks[2].y));
        }

        // ── Panes: the rail when there is room, the models beside it ────────
        // A slim, borderless rail with a single divider column when there is
        // room; a narrow screen keeps the list and drops the side road.
        let (rail_rect, divider_rect, table_rect) = if chunks[3].width >= 76 {
            let panes = Layout::horizontal([
                Constraint::Length(22),
                Constraint::Length(1),
                Constraint::Min(40),
            ])
            .split(chunks[3]);
            (panes[0], panes[1], panes[2])
        } else {
            (Rect::default(), Rect::default(), chunks[3])
        };
        self.rail_area = rail_rect;
        self.table_area = table_rect;
        self.render_rail(frame, rail_rect);
        if divider_rect.width > 0 && divider_rect.height > 0 {
            let color = if self.focus == FocusZone::Rail {
                t.accent
            } else {
                t.border
            };
            let rule = Line::from(Span::styled("│", Style::default().fg(color)));
            frame.render_widget(
                Paragraph::new(vec![rule; divider_rect.height as usize]),
                divider_rect,
            );
        }

        // One plan decides every width. The old table always asked for seven
        // columns and let ratatui squeeze all of them, which is how a real
        // header came to read `pr ct $in $o re st`.
        let columns = column_plan(table_rect.width);
        let spacing = 1u16;
        let selection_width = 2u16; // the ▸ gutter, always reserved
        let optionals = columns.context.is_some() as u16
            + columns.price.is_some() as u16
            + columns.effort.is_some() as u16;
        let shown_columns = 3 + optionals; // mark, name, status + optionals
        let gaps = shown_columns.saturating_sub(1).saturating_mul(spacing);
        let fixed = columns.mark
            + columns.status
            + columns.context.unwrap_or(0)
            + columns.price.unwrap_or(0)
            + columns.effort.unwrap_or(0);
        let name_budget = table_rect
            .width
            .saturating_sub(selection_width + gaps + fixed);
        let name_width = name_budget.min(columns.name);

        // Numeric and status columns are right-aligned inside their cells.
        let right = |text: &str, width: u16, style: Style| -> Cell<'static> {
            let room = width as usize;
            Cell::from(Line::from(Span::styled(
                format!("{:>width$}", ellipsize(text, room), width = room),
                style,
            )))
        };

        let default_model = self.current.clone();
        let mut rows: Vec<Row> = Vec::new();
        for (position, index) in self.filtered.iter().enumerate() {
            let row = &self.rows[*index];
            let selected = position == self.selected;
            let is_default = default_model.as_deref() == Some(row.id.as_str());
            let favorite = self.favorites.iter().any(|id| id == &row.id);
            let effort = self.effort(&row.id, &row.variants);
            let (status, status_color) = if row.deprecated {
                ("deprecated", t.muted)
            } else if is_default {
                ("in use", t.success)
            } else if row.connected {
                ("ready", t.muted)
            } else {
                ("no key", t.warning)
            };

            // Two glyphs, two sub-columns: the star is what you saved, the
            // dot is what a turn would use. Both stay visible when both are
            // true, instead of whichever branch happened to come first.
            let mark = Line::from(vec![
                Span::styled(
                    if favorite { "★" } else { " " },
                    Style::default().fg(t.accent),
                ),
                Span::styled(
                    if is_default { "●" } else { " " },
                    Style::default().fg(t.success),
                ),
            ]);

            // Selection is ink, not a fill: the ▸ gutter and BOLD carry it
            // when colour is stripped.
            let style = if selected && self.focus == FocusZone::Table {
                selected_ink()
            } else if selected {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(t.text)
            };

            // Primary label on the first line; muted provider/id on the
            // second. The second line is what keeps the row scannable without
            // turning the name into a run-on caption.
            let label = ellipsize(&row.label, name_width as usize);
            let mut secondary = row.provider.clone();
            if !row.id.eq_ignore_ascii_case(&row.label) {
                secondary.push_str(" · ");
                secondary.push_str(&row.id);
            }
            let name_cell = Text::from(vec![
                Line::from(Span::styled(
                    label,
                    Style::default().add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    ellipsize(&secondary, name_width as usize),
                    Style::default().fg(t.muted),
                )),
            ]);

            let mut cells = vec![Cell::from(mark), Cell::from(name_cell)];
            if let Some(width) = columns.context {
                cells.push(right(
                    &format_context(row.context),
                    width,
                    Style::default().fg(t.muted),
                ));
            }
            if let Some(width) = columns.price {
                let price = format!(
                    "{} / {}",
                    format_price(row.input_per_mtok),
                    format_price(row.output_per_mtok)
                );
                cells.push(right(&price, width, Style::default().fg(t.muted)));
            }
            if let Some(width) = columns.effort {
                let cell = match effort {
                    Some(effort) => right(&effort, width, Style::default().fg(t.accent)),
                    None => right("—", width, Style::default().fg(t.muted)),
                };
                cells.push(cell);
            }
            // Narrow panes get the status glyph, not a truncated word.
            let status_text = if columns.status < 9 {
                match status {
                    "in use" => "●",
                    "ready" => "✓",
                    "deprecated" => "–",
                    _ => "✗",
                }
            } else {
                status
            };
            cells.push(right(
                status_text,
                columns.status,
                Style::default().fg(status_color),
            ));
            rows.push(Row::new(cells).style(style));
        }

        let header_style = Style::default().fg(t.muted).add_modifier(Modifier::BOLD);
        let mut header_cells = vec![Cell::from(""), Cell::from("model")];
        if let Some(width) = columns.context {
            header_cells.push(right("ctx", width, header_style));
        }
        if let Some(width) = columns.price {
            header_cells.push(right("$/Mtok", width, header_style));
        }
        if let Some(width) = columns.effort {
            header_cells.push(right("effort", width, header_style));
        }
        header_cells.push(right(
            if columns.status < 9 { "·" } else { "status" },
            columns.status,
            header_style,
        ));
        let header = Row::new(header_cells).style(header_style);

        let mut constraints = vec![
            Constraint::Length(columns.mark),
            Constraint::Length(name_width),
        ];
        for width in [columns.context, columns.price, columns.effort]
            .into_iter()
            .flatten()
        {
            constraints.push(Constraint::Length(width));
        }
        constraints.push(Constraint::Length(columns.status));

        let table = Table::new(rows, constraints)
            .header(header)
            .column_spacing(spacing)
            .highlight_spacing(HighlightSpacing::Always)
            .row_highlight_style(Style::default().add_modifier(Modifier::BOLD))
            .highlight_symbol("▸ ");

        // The effort column's x range, measured from the same layout the table
        // drew (selection gutter, columns and the spacing between them).
        self.effort_col = match columns.effort {
            Some(width) => {
                let mut x = table_rect
                    .x
                    .saturating_add(selection_width)
                    .saturating_add(columns.mark)
                    .saturating_add(spacing); // start of the name column
                x = x.saturating_add(name_width).saturating_add(spacing);
                if let Some(context) = columns.context {
                    x = x.saturating_add(context).saturating_add(spacing);
                }
                if let Some(price) = columns.price {
                    x = x.saturating_add(price).saturating_add(spacing);
                }
                (x, x.saturating_add(width))
            }
            None => (0, 0),
        };
        let mut state = self.table.clone();
        state.select(if self.filtered.is_empty() {
            None
        } else {
            Some(self.selected)
        });
        frame.render_stateful_widget(table, table_rect, &mut state);
        self.table = state;
        self.render_detail(frame, chunks[4], app);

        frame.render_widget(Paragraph::new(self.status(chunks[5].width)), chunks[5]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                ellipsize(self.hints(), chunks[6].width as usize),
                Style::default().fg(t.muted),
            ))),
            chunks[6],
        );
        if let Some(index) = self.compare
            && let Some(row) = self.filtered.get(index).and_then(|i| self.rows.get(*i))
        {
            self.render_compare(frame, area, row, default_model.as_deref());
        }

        // The key field is drawn last, over everything: while it is open it owns
        // the keyboard, so it has to own the eye as well.
        if let Some(form) = &self.key_form {
            let width = area.width.saturating_sub(8).clamp(32, 72).min(area.width);
            let height = 5.min(area.height);
            if width > 0 && height > 0 {
                let popup = Rect::new(
                    area.x + (area.width - width) / 2,
                    area.y + (area.height - height) / 2,
                    width,
                    height,
                );
                form.render(frame, popup);
            }
        }
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("/models", "The models your provider lists (alias: /model)"),
            (
                "type",
                "Find by any word in id, name, provider or capability — partial and fuzzy",
            ),
            ("↑/↓", "Move through models; ↑ at the top reaches the tabs"),
            ("←/→", "Effort on a model row, tabs on the tab bar"),
            ("Enter", "Use this model, and make it the default"),
            ("Shift+Enter", "Use it for this session only"),
            ("Tab", "Cycle tabs → providers → models"),
            (
                "Ctrl+F",
                "Save to the saved tab — Enter on the rail still connects a key",
            ),
            ("Ctrl+R", "Ask the provider you are viewing for its list"),
            ("Alt+C", "Compare with the current model"),
            ("Alt+S, Ctrl+S", "Sort field, direction"),
            ("Alt+P", "Jump to the provider rail"),
            ("Alt+0", "Clear the provider filter"),
            ("wheel / click", "Scroll, pick a tab, pick a model, use it"),
            ("esc", "Clear the search, then the provider, then close"),
        ]
    }
}

impl ModelsOverlay {
    /// The strip under the list: the highlighted model's facts, always on
    /// screen. The old alt+i popup hid them behind a key and rendered a
    /// sentence chopped in half by the array it was built from.
    fn render_detail(&self, frame: &mut Frame, area: Rect, app: &App) {
        let t = tokens();
        let Some(row) = self.row() else {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    if self.rows.is_empty() {
                        "no models listed — ctrl+r asks the provider".to_string()
                    } else {
                        "nothing selected".to_string()
                    },
                    Style::default().fg(t.muted),
                ))),
                area,
            );
            return;
        };
        if area.height < 2 || area.width < 20 {
            return;
        }
        let provider = display_name(&row.provider);
        let id_room = (area.width as usize)
            .saturating_sub(row.label.chars().count() + provider.chars().count() + 12)
            .max(4);
        let head = Line::from(vec![
            Span::styled(
                row.label.clone(),
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("   {}", ellipsize(&row.id, id_room)),
                Style::default().fg(t.muted),
            ),
            Span::styled(format!("   {provider}"), Style::default().fg(t.muted)),
        ]);
        let price = match (row.input_per_mtok, row.output_per_mtok) {
            (Some(input), Some(output)) => format!(
                "${} / ${} per Mtok",
                format_price(Some(input)),
                format_price(Some(output))
            ),
            _ if memnoth_provider_registry::billing_for(&row.provider)
                == memnoth_provider_registry::Billing::IncludedUsage =>
            {
                "included in plan · no per-token price".to_string()
            }
            _ => "price unknown".to_string(),
        };
        let caps = [
            row.tools.then_some("tools"),
            row.vision.then_some("vision"),
            row.json.then_some("json"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let caps = if caps.is_empty() {
            "no tool calling".to_string()
        } else {
            caps
        };
        let variants = self.variants_for_row(row, app);
        let effort = match (self.effort(&row.id, &variants), variants.is_empty()) {
            (Some(effort), _) => format!("{effort} ({})", variants.join(" / ")),
            (None, false) => format!("— ({})", variants.join(" / ")),
            (None, true) => "no declared effort".to_string(),
        };
        let label_style = Style::default().fg(t.muted);
        let value_style = Style::default().fg(t.text);
        let sep = || -> Span<'static> { Span::styled("  ·  ", Style::default().fg(t.border)) };
        let facts = Line::from(vec![
            Span::styled("ctx ", label_style),
            Span::styled(format_context(row.context), value_style),
            sep(),
            Span::styled("price ", label_style),
            Span::styled(price, value_style),
            sep(),
            Span::styled("caps ", label_style),
            Span::styled(caps, value_style),
            sep(),
            Span::styled("effort ", label_style),
            Span::styled(effort, value_style),
        ]);
        frame.render_widget(Paragraph::new(vec![head, facts]), area);
    }

    fn render_compare(&self, frame: &mut Frame, area: Rect, row: &ModelRow, default: Option<&str>) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let t = tokens();
        let current = default.unwrap_or("(none)");
        let width = area.width.min(((area.width as u32 * 3 / 4) as u16).max(56));
        let height = 11.min(area.height);
        let popup = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        crate::tui::theme::clear_with(frame, popup, t.surface);

        // 100k in, 4k out: one long session turn, so the numbers are comparable
        // rather than abstract.
        let estimate = |model: &ModelRow| match (model.input_per_mtok, model.output_per_mtok) {
            (Some(input), Some(output)) => {
                format!("${:.2}", input * 0.1 + output * 0.004)
            }
            _ => "unpriced".to_string(),
        };
        let current_row = self.rows.iter().find(|candidate| candidate.id == current);
        let price = |model: Option<&ModelRow>, pick: fn(&ModelRow) -> Option<f64>| match model {
            Some(model) => format_price(pick(model)),
            None => "—".to_string(),
        };

        let inner = width.saturating_sub(2);
        let label_w = 18u16.min(inner.saturating_sub(2));
        let data_w = inner.saturating_sub(label_w);
        let current_w = data_w / 2;
        let selected_w = data_w.saturating_sub(current_w);
        let lw = label_w as usize;
        let cw = current_w as usize;
        let sw = selected_w as usize;
        let row_line = |label: &str,
                        current_value: &str,
                        selected_value: &str,
                        label_style: Style,
                        current_style: Style,
                        selected_style: Style|
         -> Line<'static> {
            Line::from(vec![
                Span::styled(format!("{:<lw$}", truncate(label, lw)), label_style),
                Span::styled(
                    format!("{:>cw$}", truncate(current_value, cw)),
                    current_style,
                ),
                Span::styled(
                    format!("{:>sw$}", truncate(selected_value, sw)),
                    selected_style,
                ),
            ])
        };
        let muted = Style::default().fg(t.muted);
        let ink = Style::default().fg(t.text);
        let accent_bold = Style::default().fg(t.accent).add_modifier(Modifier::BOLD);

        let current_provider = current_row.map(|model| model.provider.as_str());
        let current_context = format_context(current_row.map(|model| model.context).unwrap_or(0));
        let current_input = price(current_row, |model| model.input_per_mtok);
        let current_output = price(current_row, |model| model.output_per_mtok);
        let current_estimate = current_row.map(estimate).unwrap_or_else(|| "—".to_string());
        let selected_estimate = estimate(row);

        let lines = vec![
            row_line(
                "compare",
                "current",
                "selected",
                accent_bold,
                muted,
                accent_bold,
            ),
            row_line("model", current, &row.id, muted, muted, ink),
            row_line(
                "provider",
                current_provider.unwrap_or("—"),
                &row.provider,
                muted,
                muted,
                ink,
            ),
            row_line(
                "context",
                &current_context,
                &format_context(row.context),
                muted,
                muted,
                ink,
            ),
            row_line(
                "input $/Mtok",
                &current_input,
                &format_price(row.input_per_mtok),
                muted,
                muted,
                ink,
            ),
            row_line(
                "output $/Mtok",
                &current_output,
                &format_price(row.output_per_mtok),
                muted,
                muted,
                ink,
            ),
            row_line(
                "100k in + 4k out",
                &current_estimate,
                &selected_estimate,
                muted,
                muted,
                ink,
            ),
            Line::from(""),
            Line::from(Span::styled("↑↓ scroll · esc/i/q closes", muted)),
        ];

        // Arrows scroll the body; the key row stays pinned at the bottom.
        let visible = popup.height.saturating_sub(2) as usize;
        let (footer_line, body) = lines.split_last().expect("compare lines are non-empty");
        let body_room = visible.saturating_sub(1).max(1);
        let start = self
            .compare_scroll
            .min(body.len().saturating_sub(body_room));
        let end = (start + body_room).min(body.len());
        let mut shown: Vec<Line> = body[start..end].to_vec();
        shown.push(footer_line.clone());

        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.border));
        frame.render_widget(Paragraph::new(shown).block(block), popup);
    }
}

fn truncate(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if text.chars().count() <= max {
        return text.to_string();
    }
    if max == 1 {
        return "…".to_string();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened_overlay() -> ModelsOverlay {
        let mut overlay = ModelsOverlay::new();
        overlay.show();
        overlay.rows = catalogue();
        overlay.apply_filters();
        overlay
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn search_is_multiword_fuzzy_and_ranked() {
        let rows = catalogue();
        let sonnet = rows
            .iter()
            .find(|row| row.id == "claude-sonnet-4-5")
            .expect("sonnet is in the catalogue");
        let exact = search_score(sonnet, "claude sonnet").expect("both words match");
        let fuzzy = search_score(sonnet, "cs45").expect("letters in order match");
        assert!(fuzzy >= exact, "a literal hit must outrank a scattered one");
        assert!(
            search_score(sonnet, "sonnet gpt").is_none(),
            "every word must land on the row"
        );

        let mut overlay = opened_overlay();
        overlay.search = "sonnet".into();
        overlay.apply_filters();
        assert_eq!(
            overlay.row().map(|row| row.id.as_str()),
            Some("claude-sonnet-4-5"),
            "the model people named comes first"
        );
    }

    /// A fragment of a word is enough — the person does not have to know the
    /// whole id or even where the fragment sits.
    #[test]
    fn partial_words_find_models_by_a_fragment() {
        let rows = catalogue();
        let claude = rows
            .iter()
            .find(|row| row.id == "claude-sonnet-4-5")
            .expect("sonnet is in the catalogue");
        assert!(search_score(claude, "aude").is_some(), "mid-word fragment");
        assert!(search_score(claude, "net").is_some(), "tail fragment");
        assert!(search_score(claude, "claude").is_some(), "whole word");

        let mut overlay = opened_overlay();
        overlay.search = "aude".into();
        overlay.apply_filters();
        assert!(
            overlay
                .filtered
                .iter()
                .all(|index| overlay.rows[*index].id.contains("claude")),
            "only rows with the fragment survive"
        );
    }

    /// Token order in the query is irrelevant, and the tokens may sit far apart
    /// in the id: "claude sonnet" reaches `claude-3-5-sonnet` too.
    #[test]
    fn out_of_order_tokens_still_find_the_model() {
        let rows = catalogue();
        let sonnet = rows
            .iter()
            .find(|row| row.id == "claude-sonnet-4-5")
            .expect("sonnet is in the catalogue");
        assert_eq!(
            search_score(sonnet, "sonnet claude"),
            search_score(sonnet, "claude sonnet"),
            "the order of the typed words does not matter"
        );

        let spaced = ModelRow {
            id: "claude-3-5-sonnet".into(),
            label: "Claude 3.5 Sonnet".into(),
            provider: "anthropic".into(),
            context: 200_000,
            max_output: 8_192,
            input_per_mtok: None,
            output_per_mtok: None,
            variants: Vec::new(),
            tools: true,
            vision: true,
            json: false,
            deprecated: false,
            live: false,
            connected: false,
            search_fields: Vec::new(),
        };
        let mut spaced = spaced;
        spaced.refresh_search_fields();
        assert!(
            search_score(&spaced, "claude sonnet").is_some(),
            "words with numbers between them still match"
        );
        assert!(
            search_score(&spaced, "c3s").is_some(),
            "letters in order skip the separators and digits"
        );
    }

    /// Single-character mistakes in long tokens still land, while a short
    /// token is never allowed to typo-match everything on the screen.
    #[test]
    fn a_single_character_typo_matches_long_tokens_only() {
        let rows = catalogue();
        let gpt5 = rows
            .iter()
            .find(|row| row.id == "gpt-5")
            .expect("gpt-5 is in the catalogue");
        assert!(
            search_score(gpt5, "gtp-5").is_some(),
            "two swapped letters still find the model"
        );

        // Directly on a field, so the tier and the length gate are both
        // checked without another field offering a luckier match.
        assert!(
            field_token_score("openai", "openia").is_some(),
            "a swap in a five-letter token is a typo hit"
        );
        assert!(
            field_token_score("openai", "xpe").is_none(),
            "a three-letter token must not typo-match everything"
        );
        assert!(
            field_token_score("gpt", "gxpt").is_some(),
            "one inserted letter in a four-letter token is allowed"
        );
        assert!(
            !within_one_edit("openia", "anthropic"),
            "bounded to one edit"
        );
    }

    /// A provider the person knows by name — not by model id — finds its rows.
    #[test]
    fn provider_name_search_finds_that_providers_models() {
        let mut overlay = opened_overlay();
        overlay.search = "openai".into();
        overlay.apply_filters();
        assert!(!overlay.filtered.is_empty(), "the provider is searchable");
        // Gateways also host OpenAI models, so those rows may appear below
        // the native provider's exact match; the native provider ranks first.
        assert!(
            overlay
                .filtered
                .first()
                .is_some_and(|index| overlay.rows[*index].provider == "openai"),
            "the named provider's rows rank first: {:?}",
            overlay
                .filtered
                .iter()
                .map(|index| overlay.rows[*index].provider.as_str())
                .collect::<Vec<_>>()
        );

        overlay.search = "anthropic".into();
        overlay.apply_filters();
        assert!(
            overlay
                .filtered
                .iter()
                .any(|index| overlay.rows[*index].provider == "anthropic"),
            "the other provider is searchable too"
        );
        assert!(
            overlay.filtered.iter().all(|index| {
                let row = &overlay.rows[*index];
                row.provider == "anthropic" || row.id.contains("anthropic")
            }),
            "a gateway id that names anthropic may match, but nothing else does"
        );
    }

    /// A query that shares nothing with any field finds nothing, rather than
    /// filling the list with arbitrary rows.
    #[test]
    fn a_query_with_no_overlap_matches_nothing() {
        let rows = catalogue();
        assert!(
            rows.iter().all(|row| search_score(row, "zzqvx").is_none()),
            "no row claims a gibberish query"
        );
        let mut overlay = opened_overlay();
        overlay.search = "zzqvx".into();
        overlay.apply_filters();
        assert!(overlay.filtered.is_empty(), "the list is empty");
        assert!(overlay.table.offset() == 0 && overlay.row().is_none());
    }

    /// Verbatim beats prefix, which beats a mid-word substring, which beats a
    /// scattered subsequence, which beats a typo. Ties keep the column order.
    #[test]
    fn match_quality_is_ranked_exact_prefix_substring_subsequence_typo() {
        let field = "gpt-4o";
        let exact = field_token_score(field, "gpt-4o").expect("exact");
        let prefix = field_token_score(field, "gpt-").expect("prefix");
        let substring = field_token_score(field, "pt-").expect("substring");
        let subsequence = field_token_score(field, "g4o").expect("subsequence");
        let typo = field_token_score(field, "gtp-4o").expect("typo");
        assert!(
            exact < prefix && prefix < substring && substring < subsequence && subsequence < typo,
            "exact {exact} < prefix {prefix} < substring {substring} \
             < subsequence {subsequence} < typo {typo}"
        );

        // The compact alias makes a separator-free query an exact hit, so it
        // outranks a longer model that only starts with those letters.
        let rows = catalogue();
        let gpt4o = rows
            .iter()
            .find(|row| row.id == "gpt-4o")
            .expect("gpt-4o is in the catalogue");
        let mini = rows
            .iter()
            .find(|row| row.id == "gpt-4o-mini")
            .expect("gpt-4o-mini is in the catalogue");
        let strong = search_score(gpt4o, "gpt4o").expect("gpt4o matches");
        let weak = search_score(mini, "gpt4o").expect("the mini also matches");
        assert!(strong < weak, "the exact alias wins over a prefix hit");
    }

    /// Nothing typed means no filter at all, and a zero score cannot change
    /// the order the columns already impose.
    #[test]
    fn an_empty_query_shows_every_model() {
        let rows = catalogue();
        assert!(rows.iter().all(|row| search_score(row, "") == Some(0)));
        assert!(rows.iter().all(|row| search_score(row, "   ") == Some(0)));
        let overlay = opened_overlay();
        assert_eq!(overlay.filtered.len(), overlay.rows.len());
        let mut sorted: Vec<usize> = (0..overlay.rows.len()).collect();
        sorted.sort_by(|left, right| {
            overlay.rows[*left]
                .provider
                .cmp(&overlay.rows[*right].provider)
                .then(overlay.rows[*left].id.cmp(&overlay.rows[*right].id))
        });
        assert_eq!(overlay.filtered, sorted, "the column order is untouched");
    }

    /// Enter on a model whose provider has no key asks for the key here and
    /// keeps the chosen row. Refusing and naming another screen made the person
    /// leave, connect, and come back to pick the same row again.
    #[test]
    fn enter_on_a_keyless_model_opens_the_key_field_and_keeps_the_choice() {
        let mut overlay = opened_overlay();
        let mut app = App::new("s", false);
        let position = overlay
            .filtered
            .iter()
            .position(|index| !overlay.rows[*index].connected)
            .expect("the catalogue lists providers this machine has no key for");
        overlay.selected = position;
        let row = overlay.rows[overlay.filtered[position]].clone();

        overlay.handle_key(key(KeyCode::Enter), &mut app);

        let form = overlay.key_form.as_ref().expect("the key field opens");
        assert_eq!(form.provider(), row.provider.as_str());
        assert_eq!(overlay.wanted.as_deref(), Some(row.id.as_str()));
        assert!(
            app.config.provider.is_none(),
            "nothing is written before a key exists"
        );
        assert!(
            !overlay.note.as_ref().expect("a note").0,
            "the note says what is missing"
        );
    }

    /// The rail says which providers can answer, and Enter either narrows the
    /// list to one or asks for the key that is missing.
    #[test]
    fn the_rail_shows_key_state_and_connects_what_it_cannot_use() {
        let mut overlay = opened_overlay();
        let mut app = App::new("s", false);
        overlay.rail = vec![
            RailEntry {
                name: "anthropic".into(),
                display: "Anthropic (Claude)".into(),
                ready: true,
                count: 3,
                loaded: true,
                active: false,
            },
            RailEntry {
                name: "openai".into(),
                display: "OpenAI".into(),
                ready: false,
                count: 2,
                loaded: false,
                active: false,
            },
        ];

        overlay.focus = FocusZone::Rail;
        overlay.rail_selected = 0;
        overlay.handle_key(key(KeyCode::Enter), &mut app);
        assert_eq!(overlay.provider_filter.as_deref(), Some("anthropic"));
        assert!(
            overlay.key_form.is_none(),
            "a connected provider needs no key"
        );
        assert_eq!(overlay.focus, FocusZone::Table);

        overlay.focus = FocusZone::Rail;
        overlay.rail_selected = 1;
        overlay.handle_key(key(KeyCode::Enter), &mut app);
        assert_eq!(
            overlay.key_form.as_ref().map(|form| form.provider()),
            Some("openai"),
            "a provider with no key asks for it right there"
        );
    }

    /// A character typed for a key must never also land in the search behind
    /// it: the field owns the keyboard while it is open.
    #[test]
    fn the_open_key_field_swallows_typing() {
        let mut overlay = opened_overlay();
        let mut app = App::new("s", false);
        overlay.key_form = Some(crate::tui::overlays::provider_key::KeyForm::new(
            "openai", "OpenAI",
        ));

        overlay.handle_key(key(KeyCode::Char('z')), &mut app);

        assert!(overlay.search.is_empty(), "the letter went to the key");
        assert_eq!(
            overlay.key_form.as_ref().map(|form| form.masked()),
            Some("•".to_string())
        );
    }

    /// Typing filters without a prefix key: the search is on from the moment
    /// the screen opens.
    #[test]
    fn typing_searches_without_a_slash() {
        let mut overlay = opened_overlay();
        let mut app = App::new("s", false);
        for ch in "deepseek".chars() {
            overlay.handle_key(key(KeyCode::Char(ch)), &mut app);
        }
        assert_eq!(overlay.search, "deepseek");
        assert!(
            overlay.filtered.iter().all(|index| overlay.rows[*index]
                .id
                .to_ascii_lowercase()
                .contains("deepseek")),
            "every row the filter kept names deepseek"
        );
        // One esc clears the filter rather than closing the screen.
        overlay.handle_key(key(KeyCode::Esc), &mut app);
        assert!(overlay.search.is_empty());
        // A second esc closes.
        let action = overlay.handle_key(key(KeyCode::Esc), &mut app);
        assert!(matches!(action, OverlayAction::Close));
    }

    /// The arrows belong to the focused zone: on the tab bar they cycle tabs,
    /// and up past the first model reaches that bar.
    #[test]
    fn the_arrows_answer_to_the_focused_zone() {
        let mut overlay = opened_overlay();
        let mut app = App::new("s", false);
        assert!(overlay.focus == FocusZone::Table);
        overlay.handle_key(key(KeyCode::Up), &mut app);
        assert!(overlay.focus == FocusZone::Tabs, "up past the first row");
        let before = overlay.tab;
        overlay.handle_key(key(KeyCode::Right), &mut app);
        assert_ne!(overlay.tab, before, "right on the tab bar changes tab");
        overlay.handle_key(key(KeyCode::Left), &mut app);
        assert_eq!(overlay.tab, before, "left returns to the first tab");
        overlay.handle_key(key(KeyCode::Down), &mut app);
        assert!(overlay.focus == FocusZone::Table, "down returns to models");
        // On a model row, the same arrows change reasoning effort instead.
        let position = overlay
            .filtered
            .iter()
            .position(|index| !overlay.rows[*index].variants.is_empty())
            .expect("a reasoning model is listed");
        overlay.selected = position;
        let id = overlay.rows[overlay.filtered[position]].id.clone();
        let first = overlay.effort(&id, &overlay.rows[overlay.filtered[position]].variants);
        overlay.handle_key(key(KeyCode::Right), &mut app);
        let next = overlay.effort(&id, &overlay.rows[overlay.filtered[position]].variants);
        assert_ne!(first, next, "right on a model steps the effort");
    }

    /// The wheel moves the selection without a click, and clicking a tab
    /// quarter focuses the tab bar.
    #[test]
    fn wheel_and_click_reach_the_list() {
        let mut overlay = opened_overlay();
        // Pretend a frame was drawn at a known rect.
        overlay.tabs_area = Rect::new(0, 0, 80, 3);
        overlay.table_area = Rect::new(0, 5, 80, 10);
        let mut app = App::new("s", false);
        let mouse = |kind| MouseEvent {
            kind,
            column: 5,
            row: 1,
            modifiers: KeyModifiers::NONE,
        };
        overlay.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left)), &mut app);
        assert!(overlay.focus == FocusZone::Tabs);
        assert!(overlay.tab == Tab::All, "leftmost quarter is All");
        // The wheel follows the focused zone, so a wheel over the tab bar
        // cycles tabs — and over the models it moves the selection.
        overlay.handle_key(key(KeyCode::Down), &mut app);
        assert!(overlay.focus == FocusZone::Table);
        let wheel = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 10,
            row: 8,
            modifiers: KeyModifiers::NONE,
        };
        overlay.handle_mouse(wheel, &mut app);
        assert!(overlay.selected > 0, "the wheel moved the selection");
    }

    /// A stored key is enough for the rail, even when the session is configured
    /// for a different provider. This is the state `/models` sees right after a
    /// key is written for a provider it is not currently using.
    #[test]
    fn a_stored_key_makes_its_provider_ready() {
        let stored =
            std::collections::BTreeMap::from([("custom".to_string(), "sk-test".to_string())]);
        assert!(provider_ready(&stored, None, "custom"));
        assert!(!provider_ready(
            &std::collections::BTreeMap::new(),
            None,
            "custom"
        ));
    }

    /// The provider's list supplies ids; the catalogue still supplies the label,
    /// price and capabilities for an id both know. Losing them made a live model
    /// look less capable than the built-in row it replaced.
    #[test]
    fn live_rows_keep_catalogue_metadata() {
        let mut overlay = opened_overlay();
        overlay.rail = vec![RailEntry {
            name: "kilo".into(),
            display: "Kilo Gateway".into(),
            ready: true,
            count: 1,
            loaded: false,
            active: false,
        }];
        let models = vec![crate::provider::ProviderModel {
            id: "anthropic/claude-sonnet-4.5".into(),
            context_window: None,
            reasoning_efforts: None,
        }];

        overlay.replace_live_rows("kilo", &models);
        overlay.live_for.insert("kilo".into());
        overlay.sync_rail_entry("kilo");

        let row = overlay
            .rows
            .iter()
            .find(|row| row.id == "anthropic/claude-sonnet-4.5")
            .expect("the live row is present");
        assert!(row.live);
        assert_eq!(row.label, "Claude Sonnet 4.5 (gateway)");
        assert_eq!(row.input_per_mtok, Some(3.0));
        assert!(row.tools && row.vision, "capabilities survived the merge");
        assert_eq!(row.context, 200_000);
        assert_eq!(overlay.rail[0].count, 1);
        assert!(overlay.rail[0].loaded);
    }

    /// Reopening the browser restores every list this process already fetched;
    /// the old overlay-owned cache was dropped with the overlay.
    #[test]
    fn cached_lists_are_restored_on_open() {
        let mut app = App::new("s", false);
        app.record_models(&ModelsLoaded {
            request_id: 0,
            provider: "kilo".into(),
            models: vec![crate::provider::ProviderModel {
                id: "kilo/live-model".into(),
                context_window: None,
                reasoning_efforts: None,
            }],
            error: None,
        });
        let mut overlay = opened_overlay();
        overlay.apply_cached_models(&app);

        assert!(overlay.live_for.contains("kilo"));
        assert!(
            overlay
                .rows
                .iter()
                .any(|row| row.id == "kilo/live-model" && row.live),
            "the cached live row came back"
        );
    }

    /// Invalidating a cache supersedes a request already in flight: the
    /// pre-key answer must not land after the new key was accepted.
    #[test]
    fn a_superseded_request_cannot_write_the_cache() {
        let mut app = App::new("s", false);
        app.invalidate_models("kilo");
        app.record_models(&ModelsLoaded {
            request_id: 0,
            provider: "kilo".into(),
            models: vec![crate::provider::ProviderModel {
                id: "old/answer".into(),
                context_window: None,
                reasoning_efforts: None,
            }],
            error: None,
        });
        assert!(
            app.cached_models("kilo").is_none(),
            "the answer from before the invalidation was written"
        );
    }

    /// The cache survives a refresh failure: "the endpoint is down" must not
    /// become "this provider has no models".
    #[test]
    fn a_failed_refresh_keeps_the_last_model_list() {
        let mut app = App::new("s", false);
        let ok = ModelsLoaded {
            request_id: 0,
            provider: "kilo".into(),
            models: vec![crate::provider::ProviderModel {
                id: "kilo/model".into(),
                context_window: Some(1000),
                reasoning_efforts: None,
            }],
            error: None,
        };
        app.record_models(&ok);
        assert!(app.models_are_fresh("kilo"));
        assert!(!app.request_models(
            "kilo".into(),
            Kind::Kilo,
            "https://127.0.0.1:1".into(),
            None
        ));

        let failed = ModelsLoaded {
            request_id: 1,
            provider: "kilo".into(),
            models: Vec::new(),
            error: Some("offline".into()),
        };
        app.record_models(&failed);
        let cached = app.cached_models("kilo").expect("cached");
        assert_eq!(cached.models.len(), 1);
        assert!(cached.error.is_some());

        app.invalidate_models("kilo");
        assert!(!app.models_are_fresh("kilo"));
    }

    #[test]
    fn the_catalogue_is_priced_from_the_shared_table() {
        let rows = catalogue();
        let sonnet = rows
            .iter()
            .find(|row| row.id == "claude-sonnet-4-5")
            .expect("sonnet is in the catalogue");
        assert_eq!(sonnet.input_per_mtok, Some(3.0));
        assert_eq!(sonnet.output_per_mtok, Some(15.0));
    }

    #[test]
    fn only_reasoning_models_offer_effort_levels() {
        assert!(
            variants_for("o3", "openai")
                .iter()
                .any(|value| value == "high")
        );
        assert!(
            variants_for("gpt-5.4", "openai")
                .iter()
                .any(|value| value == "xhigh")
        );
        assert!(
            variants_for("claude-sonnet-4-6", "anthropic")
                .iter()
                .any(|value| value == "high")
        );
        assert!(variants_for("claude-sonnet-4-5", "anthropic").is_empty());
        assert!(variants_for("gpt-4o", "openai").is_empty());
    }

    /// A model the endpoint does not describe can still have effort levels the
    /// person knows it accepts. The browser and the turn path read the same
    /// config override, so neither reports "no effort" while the other sends it.
    #[test]
    fn a_configured_effort_override_is_honoured_in_the_browser() {
        let mut overlay = opened_overlay();
        let mut app = App::new("s", false);
        app.config.provider = Some(crate::provider::ProviderConfig {
            reasoning_efforts: Some(vec!["low".into(), "high".into()]),
            reasoning_efforts_model: Some("claude-sonnet-4-5".into()),
            ..Default::default()
        });
        let row = overlay
            .rows
            .iter()
            .find(|row| row.id == "claude-sonnet-4-5")
            .cloned()
            .expect("sonnet is in the catalogue");
        assert!(row.variants.is_empty(), "the catalogue has no levels here");
        assert_eq!(
            overlay.variants_for_row(&row, &app),
            vec!["low".to_string(), "high".to_string()]
        );

        overlay.focus("claude-sonnet-4-5");
        overlay.cycle_effort(&app, true);
        let variants = overlay.variants_for_row(&row, &app);
        assert_eq!(overlay.effort(&row.id, &variants), Some("low".to_string()));
    }

    #[test]
    fn an_unknown_model_sorts_last_and_prints_as_unknown() {
        assert_eq!(format_price(None), "—");
        assert_eq!(
            cmp_price(Some(1.0), None),
            std::cmp::Ordering::Less,
            "a priced model outranks an unpriced one"
        );
    }

    #[test]
    fn context_windows_read_as_tokens_people_recognise() {
        assert_eq!(format_context(200_000), "200k");
        assert_eq!(format_context(1_000_000), "1M");
        assert_eq!(format_context(0), "—");
    }

    /// The provider's own list is named once, in the identity line. The old
    /// page stamped `live` on all 476 rows, which is a property of the list,
    /// not of each model.
    #[test]
    fn a_live_list_is_named_once_and_not_on_every_row() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut overlay = opened_overlay();
        overlay.provider_filter = Some("kilo".into());
        overlay.live_for.insert("kilo".into());
        overlay.apply_filters();

        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        let app = App::new("s", false);
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &app))
            .expect("draw must not fail");

        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(text.contains("Kilo Gateway"), "{text}");
        assert!(text.contains("listed"), "the source is said once: {text}");
        assert!(
            !text.contains(" live"),
            "a per-row marker is noise on all 476 rows: {text}"
        );
    }

    #[test]
    fn the_rail_walks_the_order_it_draws() {
        let mut overlay = opened_overlay();
        overlay.rail = vec![
            RailEntry {
                name: "openai".into(),
                display: "OpenAI".into(),
                ready: false,
                count: 0,
                loaded: false,
                active: false,
            },
            RailEntry {
                name: "anthropic".into(),
                display: "Anthropic".into(),
                ready: true,
                count: 3,
                loaded: true,
                active: false,
            },
        ];
        assert_eq!(overlay.rail_order(), vec![1, 0], "connected first");
        // The keyless provider is drawn second; walking up from it lands on
        // the row that is above it on screen, not on a stored index.
        overlay.rail_selected = 0;
        overlay.rail_by(-1);
        assert_eq!(overlay.rail_selected, 1);
        overlay.rail_by(1);
        assert_eq!(overlay.rail_selected, 0);
    }

    #[test]
    fn a_gateway_id_reads_as_a_name() {
        assert_eq!(pretty_label("anthropic/claude-sonnet-5"), "Claude Sonnet 5");
        assert_eq!(pretty_label("claude-opus-4.8-fa"), "Claude Opus 4.8 FA");
        assert_eq!(pretty_label("gpt-5.1"), "GPT 5.1");
        assert_eq!(pretty_label("deepseek-v3"), "DeepSeek V3");
        assert_eq!(short_display("Google (Vertex AI)"), "Google");
    }

    #[test]
    fn narrow_tables_drop_columns_instead_of_squeezing_them() {
        let total = |plan: Columns| {
            plan.mark
                + plan.name
                + plan.status
                + plan.context.unwrap_or(0)
                + plan.price.unwrap_or(0)
                + plan.effort.unwrap_or(0)
        };
        let wide = column_plan(90);
        assert!(wide.context.is_some() && wide.price.is_some() && wide.effort.is_some());
        let medium = column_plan(52);
        assert!(medium.context.is_some());
        let narrow = column_plan(40);
        assert!(narrow.name >= 18, "the name is never squeezed below 18");
        assert!(total(wide) <= 86, "a wide plan fits its width");
        assert!(total(medium) <= 48, "a medium plan fits its width");
        assert!(total(narrow) <= 36, "a narrow plan fits its width");
    }

    /// D16: the compare popup dismisses only on Esc/i/q; arrows scroll it
    /// and no key acts on the table behind it.
    #[test]
    fn the_compare_popup_dismisses_only_on_esc_i_q_and_arrows_scroll() {
        let mut overlay = opened_overlay();
        let mut app = App::new("s", false);
        overlay.compare = Some(0);
        overlay.handle_key(key(KeyCode::Down), &mut app);
        assert!(
            overlay.compare.is_some(),
            "an arrow scrolls, it does not dismiss"
        );
        assert_eq!(overlay.compare_scroll, 1);
        assert_eq!(
            overlay.selected, 0,
            "the table behind the popup does not move"
        );
        overlay.handle_key(key(KeyCode::Enter), &mut app);
        assert!(
            overlay.compare.is_some(),
            "enter does not dismiss it either"
        );
        overlay.handle_key(key(KeyCode::Esc), &mut app);
        assert!(overlay.compare.is_none(), "esc dismisses only the popup");
        assert!(
            overlay.visible,
            "esc on the popup is not esc on the browser"
        );
    }

    /// D16: Alt+P with no rail drawn says so in the status row.
    #[test]
    fn alt_p_on_a_hidden_rail_leaves_a_status_note() {
        let mut overlay = opened_overlay();
        let mut app = App::new("s", false);
        assert_eq!(overlay.rail_area.width, 0);
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char('p'), KeyModifiers::ALT),
            &mut app,
        );
        let note = overlay.note.clone().expect("a status note");
        assert!(!note.0 && note.1.contains("rail hidden"), "{note:?}");
        assert_ne!(overlay.focus, FocusZone::Rail);
    }

    /// D13: no plan exceeds its pane, at any width — the name gives way
    /// last-but-one, after the status word collapses to its glyph.
    #[test]
    fn column_plans_never_exceed_their_pane() {
        for width in [12u16, 20, 30, 43, 44, 52, 76, 90] {
            let plan = column_plan(width);
            let total = plan.mark
                + plan.name
                + plan.status
                + plan.context.unwrap_or(0)
                + plan.price.unwrap_or(0)
                + plan.effort.unwrap_or(0);
            assert!(
                total <= width.saturating_sub(4),
                "width {width}: plan total {total} exceeds the pane"
            );
        }
        assert_eq!(column_plan(43).status, 2, "glyph-only status under 44");
        assert_eq!(column_plan(44).status, 9);
    }

    /// The selected row is ink, not an orange band: the ▸ symbol and its
    /// modifiers are the cue that still reads when colour is stripped.
    #[test]
    fn selection_is_ink_with_no_fill_and_a_glyph_cue() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let t = tokens();
        let mut overlay = opened_overlay();
        let app = App::new("s", false);
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &app))
            .expect("draw must not fail");
        let buffer = terminal.backend().buffer();

        let mut saw_glyph = false;
        let mut glyph_modifier = Modifier::empty();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                let cell = &buffer[(x, y)];
                assert_ne!(cell.bg, t.selected_bg, "no selection fill at ({x},{y})");
                if cell.symbol() == "▸" {
                    saw_glyph = true;
                    glyph_modifier = cell.modifier;
                }
            }
        }
        assert!(saw_glyph, "the highlight symbol is a visible glyph");
        assert!(
            glyph_modifier.contains(Modifier::BOLD),
            "the glyph reads when colour is stripped"
        );
        assert!(
            !selected_ink().add_modifier.contains(Modifier::UNDERLINED),
            "the selected model is not underlined"
        );
    }

    #[test]
    fn the_offline_catalogue_covers_the_new_presets_honestly() {
        let rows = catalogue();
        for provider in ["opencode-console", "opencode-go", "command-code", "mistral"] {
            assert!(
                rows.iter().any(|row| row.provider == provider),
                "{provider} needs an offline fallback row"
            );
        }
        for id in [
            "mistral-large-4-0",
            "mistral-small-latest",
            "ministral-8b-latest",
            "codestral-latest",
            "opencode/gpt-4.1",
            "opencode/o3",
            "opencode-go/gpt-4.1",
            "gpt-4.1",
            "o3",
        ] {
            assert!(
                rows.iter().any(|row| row.id == id),
                "{id} should be in the curated fallback"
            );
        }
        // Every registry default for the new presets is offered offline, on
        // its own lane — no Anthropic/Google-native-only gateway ids.
        for provider in ["opencode-console", "opencode-go", "command-code", "mistral"] {
            let preset = memnoth_provider_registry::provider_by_name(provider).unwrap();
            for id in preset.default_models {
                assert!(
                    rows.iter()
                        .any(|row| row.provider == provider && row.id == *id),
                    "{provider} default {id} missing from the offline fallback"
                );
            }
        }
        // Go spends an included allowance: a per-token price would be a number
        // nobody charges. Pay-as-you-go gateways keep their list prices.
        let go: Vec<_> = rows
            .iter()
            .filter(|row| row.provider == "opencode-go")
            .collect();
        assert!(!go.is_empty());
        for row in go {
            assert_eq!(row.input_per_mtok, None, "{} must stay unpriced", row.id);
            assert_eq!(row.output_per_mtok, None);
            assert_eq!(
                memnoth_provider_registry::billing_for(&row.provider),
                memnoth_provider_registry::Billing::IncludedUsage
            );
        }
        let console = rows
            .iter()
            .find(|row| row.id == "opencode/gpt-4.1")
            .unwrap();
        assert!(console.input_per_mtok.is_some());
        for row in &rows {
            assert!(
                !memnoth_provider_registry::is_deprecated_model(&row.id),
                "{} is a retired id",
                row.id
            );
        }
    }

    #[test]
    fn the_rail_lists_gateways_and_their_aliases_are_searchable() {
        let mut overlay = opened_overlay();
        let rows = catalogue();
        overlay.rows = rows;
        overlay.rebuild_rail(&std::collections::BTreeMap::new(), None);
        let names: Vec<String> = overlay
            .rail
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        for name in ["opencode-console", "opencode-go", "command-code", "mistral"] {
            assert!(
                names.iter().any(|n| n == name),
                "{name} missing from the /models rail"
            );
        }
        overlay.provider_filter = Some("opencode-go".to_string());
        overlay.apply_filters();
        assert!(
            overlay
                .filtered
                .iter()
                .all(|index| overlay.rows[*index].provider == "opencode-go"),
            "the rail filter must isolate one lane"
        );
        // `zen` is an alias for Console, not a separate rail entry.
        assert!(!names.iter().any(|n| n == "zen"));
        assert_eq!(
            memnoth_provider_registry::resolve_alias("opencode-zen")
                .unwrap()
                .name,
            "opencode-console"
        );
        assert_eq!(
            crate::tui::app::MODEL_LIST_TTL,
            std::time::Duration::from_secs(300),
            "catalogues are live with a TTL, never fetched on every frame"
        );
        // Alias, billing and env-var words find the right lane only.
        for (query, expected) in [("zen", "opencode-console"), ("included", "opencode-go")] {
            overlay.provider_filter = None;
            overlay.search = query.into();
            overlay.apply_filters();
            assert!(!overlay.filtered.is_empty(), "{query} finds nothing");
            assert!(
                overlay
                    .filtered
                    .iter()
                    .all(|index| overlay.rows[*index].provider == expected),
                "search {query:?} must stay on {expected}"
            );
        }
        // Both OpenCode lanes share one env var, so it finds both — and no other.
        overlay.search = "opencode_api_key".into();
        overlay.apply_filters();
        assert!(!overlay.filtered.is_empty());
        assert!(overlay.filtered.iter().all(|index| matches!(
            overlay.rows[*index].provider.as_str(),
            "opencode-console" | "opencode-go"
        )));
        overlay.search = "payg".into();
        overlay.apply_filters();
        assert!(
            overlay
                .filtered
                .iter()
                .all(|index| overlay.rows[*index].provider != "opencode-go"),
            "payg must not offer the included-usage lane"
        );
        assert!(
            overlay
                .filtered
                .iter()
                .any(|index| overlay.rows[*index].provider == "opencode-console"),
            "payg must offer Console"
        );
    }
}
