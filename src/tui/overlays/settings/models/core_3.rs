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
