/// One `ImpactHit`: a file, a line, the source line, and whether it is call-shaped.
///
/// The title is the file because an `ImpactHit` carries no symbol name — the
/// mention is the row, not the thing mentioned — and the tag is the relationship,
/// which is the part a reader is filtering on.
fn hit_row(hit: &Value) -> Option<PopoverRow> {
    let path = present(hit, "path")?;
    let line = hit.get("line").and_then(Value::as_i64).unwrap_or(0);
    let context = present(hit, "context").unwrap_or_default();
    let mut detail = String::new();
    if line > 0 {
        detail.push_str(&format!("line {line}"));
    }
    if !context.is_empty() {
        if !detail.is_empty() {
            detail.push_str(" · ");
        }
        detail.push_str(&context);
    }
    if detail.is_empty() {
        detail.push_str("no source line");
    }
    let row = PopoverRow::new(path, detail);
    Some(
        if hit
            .get("call_shaped")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            row.tagged("call")
        } else {
            row.tagged("mention")
        },
    )
}
fn review(data: &Value) -> Option<PopoverSpec> {
    let changes = list(data, "changes");
    if changes.is_empty() {
        return None;
    }

    let mut rows = Vec::new();
    let mut impacted = 0usize;
    for change in changes {
        let file = string(change, "file");
        let change_type = string(change, "change_type");
        rows.push(PopoverRow::section(format!("{file} · {change_type}")));
        for symbol in list(change, "symbols") {
            let name = string(symbol, "name");
            let mut detail = format!("line {}", string(symbol, "line"));
            if let Some(references) = symbol.get("references").and_then(Value::as_i64) {
                detail.push_str(&format!(" · {references} ref(s)"));
            }
            rows.push(
                PopoverRow::new(name.clone(), detail)
                    .tagged(string(symbol, "kind"))
                    .running(format!("/kg explore {name}")),
            );
        }
        if let Some(tests) = change.get("impacted_tests").and_then(Value::as_array) {
            impacted += tests.len();
        }
    }

    if !rows.iter().any(|row| !row.header) {
        return None;
    }

    // The range is part of the answer: the same counts under `--base main` and in
    // the working tree are different claims.
    let range = match (
        present(data, "base"),
        data.get("staged").and_then(Value::as_bool).unwrap_or(false),
    ) {
        (Some(base), _) => format!("since {base}"),
        (None, true) => "staged".to_string(),
        (None, false) => "unstaged".to_string(),
    };

    let mut note = String::new();
    if let Some(summary) = data.get("summary").filter(|value| value.is_object()) {
        let number = |key: &str| summary.get(key).and_then(Value::as_i64).unwrap_or(0);
        note = format!(
            "{} file(s) · {} symbol(s) · {} ref(s)",
            number("files_changed"),
            number("symbols_changed"),
            number("references_affected")
        );
        let delta = number("test_coverage_delta");
        if delta != 0 {
            note.push_str(&format!(" · tests {delta:+}"));
        }
    }
    if impacted > 0 {
        if !note.is_empty() {
            note.push_str(" · ");
        }
        note.push_str(&format!("{impacted} impacted test(s)"));
    }

    let mut spec = PopoverSpec::new(
        format!("Review: {range}"),
        "enter explores a changed symbol",
    )
    .rows(rows);
    if !note.is_empty() {
        spec = spec.note(note);
    }
    Some(spec.button(PopoverButton::run('x', "diff-impact", "/kg diff-impact")))
}
/// The first non-blank line of a snippet, trimmed and capped.
///
/// A window row is one line and a declaration is as long as its author made it,
/// so this is a preview: the verb still prints the whole snippet, and the subtitle
/// says so rather than letting a clipped line read as the source.
fn preview(definition: &Value) -> Option<String> {
    let snippet = definition.get("snippet")?.as_array()?;
    let line = snippet
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    Some(line.chars().take(60).collect())
}
/// `kg outline` — symbols grouped by the container that holds them.
fn outline(data: &Value) -> Option<PopoverSpec> {
    let symbols = list(data, "symbols");
    if symbols.is_empty() {
        return None;
    }
    let file = string(data, "file");
    let language = string(data, "language");

    let mut rows = Vec::new();
    // `None` is a marker, so the first top-level symbol always opens its section.
    let mut current: Option<Option<String>> = None;
    for symbol in symbols {
        let container = present(symbol, "container");
        if current.as_ref() != Some(&container) {
            let label = container.clone().unwrap_or_else(|| {
                if file.is_empty() {
                    "top level".to_string()
                } else {
                    format!("{file} (top level)")
                }
            });
            rows.push(PopoverRow::section(label));
            current = Some(container);
        }
        push_outline(&mut rows, symbol, 0);
    }

    let mut note = format!("{} symbol(s)", count_outline(symbols));
    if !language.is_empty() {
        note.push_str(&format!(" · {language}"));
    }
    let subtitle = if file.is_empty() {
        "one file, as the graph declares it".to_string()
    } else {
        format!("outline of {file}")
    };

    let mut spec = PopoverSpec::new("Outline", subtitle).rows(rows).note(note);
    // A button is only drawn when there is a line behind it: `/kg deps ` with no
    // file is exactly the kind of promise the slash parser refuses.
    if !file.is_empty() {
        spec = spec.button(PopoverButton::run('d', "deps", format!("/kg deps {file}")));
    }
    Some(spec)
}
/// One outline symbol and its children, indented by nesting depth.
fn push_outline(rows: &mut Vec<PopoverRow>, symbol: &Value, depth: usize) {
    let name = string(symbol, "name");
    let kind = string(symbol, "kind");
    let line = symbol.get("line").and_then(Value::as_i64).unwrap_or(0);
    let indent = "  ".repeat(depth);

    let mut row = PopoverRow::new(format!("{indent}{name}"), format!("line {line}"))
        .running(format!("/kg explore {name}"));
    if !kind.is_empty() {
        row = row.tagged(kind);
    }
    rows.push(row);

    for child in list(symbol, "children") {
        push_outline(rows, child, depth + 1);
    }
}
/// Every symbol in an outline, children included — the count the window claims.
fn count_outline(symbols: &[Value]) -> usize {
    symbols
        .iter()
        .map(|symbol| 1 + count_outline(list(symbol, "children")))
        .sum()
}
