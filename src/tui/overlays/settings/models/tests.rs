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
    assert_eq!(
        form.display(),
        display_name(&row.provider),
        "the key prompt names the selected model's provider, not the active config's"
    );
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
    let stored = std::collections::BTreeMap::from([("custom".to_string(), "sk-test".to_string())]);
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
