fn truncation_note(mut note: String, data: &Value) -> String {
    if data
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        if !note.is_empty() {
            note.push_str(" · ");
        }
        note.push_str("truncated");
    }
    note
}
fn tests_for(data: &Value) -> Option<PopoverSpec> {
    let symbol = string(data, "symbol");
    let tests = list(data, "tests");
    if tests.is_empty() {
        return None;
    }

    let rows: Vec<PopoverRow> = tests
        .iter()
        .map(|test| {
            let path = string(test, "path");
            let name = present(test, "test_name").unwrap_or_else(|| path.clone());
            PopoverRow::new(name, location(test)).tagged(string(test, "coverage_type"))
        })
        .collect();

    let inline = tests
        .iter()
        .filter(|test| string(test, "coverage_type") == "inline")
        .count();
    let mut note = format!("{} covering test(s)", rows.len());
    if inline > 0 {
        note.push_str(&format!(" · {inline} inline"));
    }

    Some(
        PopoverSpec::new(
            format!("Tests for {symbol}"),
            "inline = `#[cfg(test)] mod tests` in the declaring file",
        )
        .rows(rows)
        .note(note)
        .button(PopoverButton::run(
            'e',
            "explore",
            format!("/kg explore {symbol}"),
        )),
    )
}
