use super::*;

fn belief(name: &str) -> Belief {
    Belief {
        name: name.to_string(),
        kind: "decision".to_string(),
        confidence: 0.9,
        summary: format!("{name} is the decided thing"),
        updated: "2026-01-02 03:04 UTC".to_string(),
        facts: vec![format!("{name} was recorded")],
    }
}

#[test]
fn every_tab_is_a_local_read() {
    let overlay = ContextOverlay::new();
    assert_eq!(
        overlay.tabs,
        vec![
            ContextTab::Beliefs,
            ContextTab::Activity,
            ContextTab::Prompt,
        ],
        "no tab may exist that no local read can fill: beliefs and activity come from the vault, prompt from the assembler"
    );
}

#[test]
fn an_empty_list_is_words_not_an_empty_table() {
    let overlay = ContextOverlay::new();
    assert!(overlay.state_text().contains("nothing is believed"));
}

#[test]
fn a_read_failure_shows_its_reason_and_its_fix() {
    let mut overlay = ContextOverlay::new();
    overlay.note = Some(describe(
        &ErrorOutcome::new(crate::output::ExitCode::Unexpected, "failed to open vault")
            .with_cause("no such file")
            .with_fix("run `memnoth vault init` to create the vault"),
    ));
    let text = overlay.state_text();
    assert!(text.contains("failed to open vault"), "{text}");
    assert!(text.contains("no such file"), "{text}");
    assert!(text.contains("vault init"), "{text}");
}

#[test]
fn navigating_stops_at_the_last_belief_and_the_first() {
    let mut overlay = ContextOverlay::new();
    overlay.beliefs = vec![belief("a"), belief("b")];
    overlay.clamp();

    overlay.select(1);
    assert_eq!(overlay.selected, 1);
    overlay.select(9);
    assert_eq!(overlay.selected, 1, "there is no third row");
    overlay.select(0);
    assert_eq!(overlay.selected, 0);
}

#[test]
fn a_selection_survives_a_reload_that_shrinks_the_list() {
    let mut overlay = ContextOverlay::new();
    overlay.beliefs = vec![belief("a"), belief("b"), belief("c")];
    overlay.selected = 2;
    overlay.beliefs.truncate(1);
    overlay.clamp();
    assert_eq!(overlay.selected, 0);
}

#[test]
fn the_entities_read_is_the_shape_the_vault_returns() {
    let data = serde_json::json!({
        "entities": [
            { "name": "architecture", "kind": "decision", "summary": "event sourcing",
              "confidence": 0.75, "valid_from_iso": "2026-01-15 14:32 UTC" }
        ],
        "facts": [
            { "entity": "architecture", "content": "replay from the log" },
            { "entity": "something-else", "content": "not this entity" }
        ]
    });
    let beliefs = beliefs_from(&data);
    assert_eq!(beliefs.len(), 1);
    assert_eq!(beliefs[0].name, "architecture");
    assert_eq!(beliefs[0].kind, "decision");
    assert_eq!(beliefs[0].confidence, 0.75);
    assert_eq!(beliefs[0].facts, vec!["replay from the log".to_string()]);
}

#[test]
fn activity_marks_a_closed_version_as_closed() {
    let data = serde_json::json!({
        "facts": [
            { "name": "a", "kind": "fact", "valid_from": 0, "valid_to": null },
            { "name": "b", "kind": "fact", "valid_from": 0, "valid_to": 10 }
        ]
    });
    let rows = activity_from(&data);
    assert_eq!(rows[0].state, "active");
    assert_eq!(rows[1].state, "closed");
}

#[test]
fn selection_and_state_styles_use_tokens_and_keep_the_state_words() {
    use crate::tui::theme::{Palette, Tokens};
    use ratatui::style::Color;

    let colored = Tokens::for_palette(Palette::Dark);
    let plain = Tokens::for_palette(Palette::NoColor);

    let (selected, caption) = row_styles(true, colored);
    // Ink-only: accent foreground + bold, never a selected_bg band.
    assert_eq!(selected.fg, Some(colored.accent));
    assert_eq!(selected.bg, None, "a selected row must have no fill");
    assert!(selected.add_modifier.contains(Modifier::BOLD));
    assert_eq!(caption.fg, Some(colored.accent));
    assert_eq!(caption.bg, None);
    let (unselected, caption) = row_styles(false, colored);
    assert_eq!(unselected.bg, None);
    assert_eq!(caption.fg, Some(colored.muted));
    let (selected, caption) = row_styles(true, plain);
    // No pointer glyph on these rows, so reverse video is the NO_COLOR cue,
    // kept only in the no-colour branch.
    assert_eq!(selected.fg, None, "no ink is set when every token is Reset");
    assert_eq!(selected.bg, None);
    assert!(selected.add_modifier.contains(Modifier::REVERSED));
    assert!(caption.add_modifier.contains(Modifier::REVERSED));
    let highlight = selection_style(plain);
    assert_eq!(highlight.fg, None);
    assert_eq!(highlight.bg, None);
    assert!(highlight.add_modifier.contains(Modifier::REVERSED));
    let themed_highlight = selection_style(colored);
    assert_eq!(themed_highlight.fg, Some(colored.accent));
    assert_eq!(themed_highlight.bg, None);

    assert_eq!(
        activity_state_style("active", colored).fg,
        Some(colored.success)
    );
    assert_eq!(
        activity_state_style("closed", colored).fg,
        Some(colored.muted)
    );
    assert_eq!(activity_state_style("active", plain).fg, Some(Color::Reset));

    // NO_COLOR may not theme away the word that carries the state.
    let data = serde_json::json!({
        "facts": [
            { "name": "a", "kind": "fact", "valid_from": 0, "valid_to": null },
            { "name": "b", "kind": "fact", "valid_from": 0, "valid_to": 10 }
        ]
    });
    let rows = activity_from(&data);
    assert_eq!(rows[0].state, "active");
    assert_eq!(rows[1].state, "closed");
}
