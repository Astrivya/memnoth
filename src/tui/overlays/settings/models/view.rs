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
