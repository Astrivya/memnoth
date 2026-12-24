/// Where the selected row is, in a list where headers cannot be selected.
fn step(rows: &[PopoverRow], from: usize, forward: bool) -> usize {
    if rows.is_empty() {
        return 0;
    }
    let mut index = from;
    for _ in 0..rows.len() {
        index = if forward {
            (index + 1) % rows.len()
        } else if index == 0 {
            rows.len() - 1
        } else {
            index - 1
        };
        if !rows[index].header {
            return index;
        }
    }
    from
}
/// The first selectable row, or 0.
fn first_row(rows: &[PopoverRow]) -> usize {
    rows.iter().position(|row| !row.header).unwrap_or(0)
}
/// The last selectable row, or 0.
fn last_row(rows: &[PopoverRow]) -> usize {
    rows.iter().rposition(|row| !row.header).unwrap_or(0)
}
/// Selection and enabled-button ink: accent foreground and weight, no fill.
///
/// The `›` marker glyph and the BOLD/UNDERLINED modifiers are the cue that
/// survives NO_COLOR, when every token resolves to `Color::Reset`. A whole-row
/// background is never needed to say "this one".
fn selected_ink() -> Style {
    Style::default()
        .fg(tokens().accent)
        .add_modifier(Modifier::BOLD)
        .add_modifier(Modifier::UNDERLINED)
}
/// The first string-ish field among `keys`.
fn first_field(item: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(value) = present(item, key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}
pub(crate) fn list<'a>(data: &'a Value, key: &str) -> &'a [Value] {
    data.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}
fn teams_list(data: &Value) -> PopoverSpec {
    let teams = list(data, "teams");
    let rows = teams
        .iter()
        .map(|team| {
            let mut detail = counts(&[
                (
                    team.get("member_count")
                        .and_then(Value::as_i64)
                        .unwrap_or(0),
                    "members",
                ),
                (
                    team.get("project_count")
                        .and_then(Value::as_i64)
                        .unwrap_or(0),
                    "projects",
                ),
            ]);
            if detail.is_empty() {
                detail = "empty".to_string();
            }
            if team
                .get("is_member")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                detail.push_str(" · yours");
            }
            if team
                .get("can_manage")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                detail.push_str(" · can manage");
            }
            let id = string(team, "id");
            let mut row = PopoverRow::new(string(team, "name"), detail);
            if !id.is_empty() {
                row = row.running(format!("/teams members {id}"));
                row.detail.push_str(&format!(" · {id}"));
            }
            row
        })
        .collect::<Vec<_>>();

    PopoverSpec::new(
        format!("Teams ({})", rows.len()),
        "enter opens a team's people",
    )
    .rows(rows)
    .button(PopoverButton::open(
        'u',
        "console",
        crate::context::console_url("teams"),
    ))
}
fn keys_list(data: &Value) -> PopoverSpec {
    let keys = list(data, "keys");
    let live: Vec<&Value> = keys.iter().filter(|key| !is_revoked(key)).collect();
    let revoked: Vec<&Value> = keys.iter().filter(|key| is_revoked(key)).collect();

    let mut rows = varchar(&live, "live", false);
    rows.extend(varchar(&revoked, "revoked", true));

    PopoverSpec::new(
        format!("API keys ({})", keys.len()),
        "a key's secret is shown once, when it is minted",
    )
    .rows(rows)
    .button(PopoverButton::open(
        'u',
        "console",
        crate::context::console_url("api-keys"),
    ))
    .button(PopoverButton::run('c', "create", "/keys create"))
}
/// Key rows: the name, its prefix, and when it was last used.
fn varchar(keys: &[&Value], section: &str, revoked: bool) -> Vec<PopoverRow> {
    let mut rows = vec![PopoverRow::section(format!("{section} ({})", keys.len()))];
    if keys.is_empty() {
        return rows;
    }
    for key in keys {
        let prefix = string(key, "prefix");
        let mut detail = format!("{prefix}… · {}", string(key, "scope"));
        if let Some(last) = present(key, "last_used_at") {
            detail.push_str(&format!(" · used {last}"));
        } else if !revoked {
            detail.push_str(" · never used");
        }
        if revoked && let Some(at) = present(key, "revoked_at") {
            detail.push_str(&format!(" · revoked {at}"));
        }
        let mut row = PopoverRow::new(string(key, "name"), detail);
        if revoked {
            row = row.tagged("revoked");
        }
        rows.push(row);
    }
    rows
}
/// One reference row: where it is, and whether the line calls it or mentions it.
fn hit_row(hit: &Value) -> PopoverRow {
    let path = string(hit, "path");
    let line = hit.get("line").and_then(Value::as_i64).unwrap_or(0);
    let call_shaped = hit
        .get("call_shaped")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let context = string(hit, "context");
    let row = PopoverRow::new(
        format!("{path}:{line}"),
        if context.is_empty() {
            string(hit, "kind")
        } else {
            context
        },
    );
    if call_shaped {
        row.tagged("call")
    } else {
        row.tagged("mention")
    }
}
