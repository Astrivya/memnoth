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
/// The effort levels a model's API accepts, if any.
///
/// The predicate is the one the request path uses, so the arrows are offered on
/// exactly the models that will not answer 400 when the field is sent; the list
/// is empty everywhere else.
fn variants_for(id: &str, provider: &str) -> Vec<String> {
    crate::provider::reasoning_efforts_for(kind_of(provider), id)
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
