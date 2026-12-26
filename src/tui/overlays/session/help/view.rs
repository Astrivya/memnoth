/// A keycap: the key name on a raised surface. The active row's key takes the
/// accent role; every other key uses muted. The key text is always printed, so
/// the legend survives `NO_COLOR` where every token resolves to Reset.
fn keycap(key: &str, active: bool, t: Tokens) -> Span<'static> {
    let fg = if active { t.accent } else { t.muted };
    Span::styled(
        format!("{}  ", key),
        Style::default()
            .bg(t.surface)
            .fg(fg)
            .add_modifier(Modifier::BOLD),
    )
}
/// The row style for a binding list: selected rows take accent ink and BOLD,
/// the rest take primary text. There is no background fill — ratatui stacks
/// `highlight_style` on top of a row's own style, so a `bg` here would paint
/// the whole band. Descriptions and group names override only the foreground
/// with muted, and the leading `›` marker plus BOLD carry the selection even
/// under NO_COLOR.
fn binding_style(selected: bool, t: Tokens) -> Style {
    if selected {
        Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(t.text)
    }
}
/// The group name an overlay's help rows sit under.
fn overlay_label(kind: OverlayKind) -> &'static str {
    match kind {
        OverlayKind::Activity => "Work (Activity)",
        OverlayKind::Terminal => "Terminal",
        OverlayKind::Search => "Search Overlay",
        OverlayKind::Context => "Context Overlay",
        OverlayKind::Diff => "Diff Overlay",
        OverlayKind::Rewind => "Rewind Overlay",
        OverlayKind::Sessions => "Sessions",
        OverlayKind::Models => "Model Overlay",
        OverlayKind::Mcps => "MCPs",
        OverlayKind::Permissions => "Permissions Overlay",
        OverlayKind::Questions => "Questions",
        OverlayKind::Vault => "Vault Browser",
        OverlayKind::Memory => "Memory",
        OverlayKind::Help => "Help",
        OverlayKind::Feedback => "Feedback",
        OverlayKind::Issue => "Issue",
        OverlayKind::Onboarding => "Onboarding Tour",
        OverlayKind::Connect => "Connect",
        OverlayKind::Teams => "Teams",
        OverlayKind::Organization => "Organization",
        OverlayKind::KeyCreate => "New API Key",
        OverlayKind::Invite => "Invite",
        OverlayKind::Popover => "List Window",
        OverlayKind::Deck => "Agent Deck",
        OverlayKind::Focus => "Agent Focus",
        OverlayKind::Trace => "Agent Trace",
        OverlayKind::Checkpoints => "Checkpoints",
        OverlayKind::Dreaming => "Review · Drafts",
        OverlayKind::Inbox => "Review",
        OverlayKind::Mission => "Mission Board",
        OverlayKind::Audit => "Audit Trail",
        OverlayKind::Goal => "Goal",
        OverlayKind::Plan => "Plan",
        OverlayKind::Evidence => "Evidence",
        OverlayKind::Dossier => "Case File",
        OverlayKind::Transcript => "Transcript",
        OverlayKind::ThemePicker => "Theme Picker",
        OverlayKind::Stats => "Stats",
        OverlayKind::ContextVerify => "Context Verify",
        OverlayKind::ExitRamp => "Exit Ramp",
    }
}
