pub(crate) fn string(data: &Value, key: &str) -> String {
    match data.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    }
}
/// A field that is only worth drawing when it is present.
pub(crate) fn present(data: &Value, key: &str) -> Option<String> {
    match data.get(key) {
        Some(Value::Null) | None => None,
        Some(Value::String(text)) if text.trim().is_empty() => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => Some(other.to_string()),
    }
}
fn is_revoked(key: &Value) -> bool {
    match key.get("revoked_at") {
        Some(Value::Null) | None => false,
        Some(Value::String(text)) => !text.trim().is_empty(),
        Some(_) => true,
    }
}
/// Callers, callees, refs: the same list under three names.
fn hits_window(data: &Value, _command: &str, title: &str, key: &str) -> PopoverSpec {
    let symbol = string(data, "symbol");
    let hits = list(data, key);
    let rows: Vec<PopoverRow> = hits.iter().map(hit_row).collect();
    let calls = hits.iter().filter(|hit| is_call(hit)).count();
    PopoverSpec::new(
        format!("{title}: {symbol}"),
        "call = a call site · mention = an incidental reference",
    )
    .rows(rows)
    .note(format!("{calls} call-shaped of {}", hits.len()))
    .button(PopoverButton::run('d', "def", format!("/kg def {symbol}")))
}
fn search(data: &Value) -> PopoverSpec {
    let query = string(data, "query");
    // `kg.search` emits plain `SymbolHit`s: no call/mention split, because a
    // search match is a declaration, not an edge.
    let hits = list(data, "hits");
    let rows = hits
        .iter()
        .map(|hit| {
            let name = string(hit, "name");
            let location = format!("{}:{}", string(hit, "path"), string(hit, "line"));
            PopoverRow::new(name.clone(), location)
                .tagged(string(hit, "kind"))
                .running(format!("/kg def {name}"))
        })
        .collect::<Vec<_>>();

    let count = rows.len();
    PopoverSpec::new(
        if query.is_empty() {
            format!("Search ({count})")
        } else {
            format!("Search: {query}")
        },
        "enter shows the declaration",
    )
    .rows(rows)
    .note(format!("{count} symbols"))
}
