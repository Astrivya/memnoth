pub(crate) fn spec(command: &str, data: &Value) -> Option<PopoverSpec> {
    match command {
        "kg.explore" => explore(data),
        "kg.tree" => tree(data),
        "kg.tests_for" => tests_for(data),
        "kg.owners" => owners(data),
        "kg.review" => review(data),
        "kg.deps" => deps(data),
        "kg.cycles" => cycles(data),
        "kg.query" => query(data),
        "kg.def" => def(data),
        "kg.callpath" => callpath(data),
        "kg.outline" => outline(data),
        "kg.hotspots" => hotspots(data),
        "kg.unused_exports" => unused_exports(data),
        "kg.diff_impact" => diff_impact(data),
        "kg.status" | "kg.index" => languages(command, data),
        _ => None,
    }
}
/// `path:line`, the address every graph verb agrees on.
fn location(hit: &Value) -> String {
    let path = string(hit, "path");
    let line = hit.get("line").and_then(Value::as_i64).unwrap_or(0);
    if line > 0 {
        format!("{path}:{line}")
    } else {
        path
    }
}
/// The symbol a verb was asked about, for the buttons that ask the next question.
fn symbol_buttons(spec: PopoverSpec, symbol: &str) -> PopoverSpec {
    if symbol.is_empty() {
        return spec;
    }
    spec.button(PopoverButton::run('d', "def", format!("/kg def {symbol}")))
        .button(PopoverButton::run(
            'i',
            "impact",
            format!("/kg impact {symbol}"),
        ))
        .button(PopoverButton::run(
            't',
            "tests",
            format!("/kg tests-for {symbol}"),
        ))
}
fn explore(data: &Value) -> Option<PopoverSpec> {
    let symbol = string(data, "symbol");
    let mut rows = Vec::new();

    if let Some(definition) = data.get("definition").filter(|value| value.is_object()) {
        rows.push(PopoverRow::section("definition".to_string()));
        let prefix = present(definition, "container")
            .map(|container| format!("{container}::"))
            .unwrap_or_default();
        let mut detail = location(definition);
        let kind = string(definition, "kind");
        if !kind.is_empty() {
            detail.push_str(&format!(" · {kind}"));
        }
        rows.push(PopoverRow::new(format!("{prefix}{symbol}"), detail));
    }

    for (key, label) in [
        ("callers", "callers"),
        ("callees", "callees"),
        ("references", "references"),
    ] {
        let hits = list(data, key);
        if hits.is_empty() {
            continue;
        }
        rows.push(PopoverRow::section(format!("{label} ({})", hits.len())));
        rows.extend(hits.iter().filter_map(hit_row));
    }

    if !rows.iter().any(|row| !row.header) {
        // An unresolved symbol has nothing to browse: the verb's own text says
        // which name missed.
        return None;
    }

    let note = truncation_note(String::new(), data);
    let mut spec = PopoverSpec::new(
        format!("Explore: {symbol}"),
        "one declaration, then the three lists that point at it",
    )
    .rows(rows);
    if !note.is_empty() {
        spec = spec.note(note);
    }
    Some(symbol_buttons(spec, &symbol))
}
fn tree(data: &Value) -> Option<PopoverSpec> {
    let dir = string(data, "dir");
    let entries = list(data, "entries");
    let mut rows = Vec::new();
    let mut symbols = 0usize;

    for entry in entries {
        let path = string(entry, "path");
        let language = string(entry, "language");
        let declared = list(entry, "symbols");
        symbols += declared.len();
        rows.push(PopoverRow::section(format!(
            "{path} · {language} · {} symbol(s)",
            declared.len()
        )));
        for symbol in declared {
            let name = string(symbol, "name");
            let mut detail = format!("line {}", string(symbol, "line"));
            if let Some(container) = present(symbol, "container") {
                detail.push_str(&format!(" · in {container}"));
            }
            rows.push(
                PopoverRow::new(name.clone(), detail)
                    .tagged(string(symbol, "kind"))
                    .running(format!("/kg explore {name}")),
            );
        }
    }

    if symbols == 0 {
        return None;
    }

    Some(
        PopoverSpec::new(format!("Tree: {dir}"), "enter explores one symbol")
            .rows(rows)
            .note(format!("{symbols} symbols in {} files", entries.len())),
    )
}
fn owners(data: &Value) -> Option<PopoverSpec> {
    let path = string(data, "path");
    let mut rows = Vec::new();

    let codeowners = list(data, "codeowners");
    if !codeowners.is_empty() {
        rows.push(PopoverRow::section(format!(
            "codeowners ({})",
            codeowners.len()
        )));
        for entry in codeowners {
            let owners: Vec<String> = entry
                .get("owners")
                .and_then(Value::as_array)
                .map(|owners| {
                    owners
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            rows.push(PopoverRow::new(
                string(entry, "pattern"),
                if owners.is_empty() {
                    "no owner listed".to_string()
                } else {
                    owners.join(", ")
                },
            ));
        }
    }

    let blame = list(data, "blame");
    if !blame.is_empty() {
        rows.push(PopoverRow::section(format!("blame ({})", blame.len())));
        for entry in blame {
            let commit = string(entry, "commit");
            let short: String = commit.chars().take(7).collect();
            let mut detail = format!("line {}", string(entry, "line"));
            if let Some(date) = present(entry, "date") {
                detail.push_str(&format!(" · {date}"));
            }
            if !short.is_empty() {
                detail.push_str(&format!(" · {short}"));
            }
            rows.push(PopoverRow::new(string(entry, "author"), detail));
        }
    }

    if !rows.iter().any(|row| !row.header) {
        return None;
    }

    Some(
        PopoverSpec::new(format!("Owners: {path}"), "who to ask about this file")
            .rows(rows)
            .button(PopoverButton::run('f', "deps", format!("/kg deps {path}"))),
    )
}
fn deps(data: &Value) -> Option<PopoverSpec> {
    let file = string(data, "file");
    let mut rows = Vec::new();

    for (key, label) in [("imports", "imports"), ("imported_by", "imported by")] {
        let edges = list(data, key);
        if edges.is_empty() {
            continue;
        }
        rows.push(PopoverRow::section(format!("{label} ({})", edges.len())));
        for edge in edges {
            // One heading is this file; the other end is what the row is about.
            let other = if string(edge, "from") == file {
                string(edge, "to")
            } else {
                string(edge, "from")
            };
            let mut detail = string(edge, "kind");
            let line = edge.get("line").and_then(Value::as_i64).unwrap_or(0);
            if line > 0 {
                if detail.is_empty() {
                    detail.push_str(&format!("line {line}"));
                } else {
                    detail.push_str(&format!(" · line {line}"));
                }
            }
            rows.push(PopoverRow::new(other, detail));
        }
    }

    if !rows.iter().any(|row| !row.header) {
        return None;
    }

    // The follow-ups first, then the same file's other questions: a dependency
    // list is read next to the tests and the owners, not instead of them.
    let mut spec = PopoverSpec::new(
        format!("Deps: {file}"),
        "one direction per section, as the imports are written",
    )
    .rows(rows);
    for button in follow_buttons(data) {
        spec = spec.button(button);
    }
    if !file.is_empty() {
        spec = spec
            .button(PopoverButton::run(
                'o',
                "owners",
                format!("/kg owners {file}"),
            ))
            .button(PopoverButton::run('c', "cycles", "/kg cycles".to_string()));
    }
    Some(spec)
}
fn cycles(data: &Value) -> Option<PopoverSpec> {
    let cycles = list(data, "cycles");
    if cycles.is_empty() {
        return None;
    }

    let rows: Vec<PopoverRow> = cycles
        .iter()
        .map(|cycle| {
            let files: Vec<String> = cycle
                .get("files")
                .and_then(Value::as_array)
                .map(|files| {
                    files
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let first = files
                .first()
                .cloned()
                .unwrap_or_else(|| "cycle".to_string());
            let rest: Vec<String> = files.iter().skip(1).cloned().collect();
            let mut row = PopoverRow::new(
                first.clone(),
                if rest.is_empty() {
                    "one file".to_string()
                } else {
                    rest.join(" → ")
                },
            )
            .tagged(format!("{} file(s)", files.len()));
            if !first.is_empty() {
                row = row.running(format!("/kg deps {first}"));
            }
            row
        })
        .collect();

    Some(
        PopoverSpec::new(
            format!("Import cycles ({})", rows.len()),
            "enter reads one file's edges",
        )
        .rows(rows)
        .note("a cycle is a set of files that import each other, not a call chain"),
    )
}
fn query(data: &Value) -> Option<PopoverSpec> {
    let results = list(data, "results");
    if results.is_empty() {
        return None;
    }

    let rows: Vec<PopoverRow> = results
        .iter()
        .map(|result| {
            let symbol = string(result, "symbol");
            let detail = {
                let file = string(result, "file");
                let line = result.get("line").and_then(Value::as_i64).unwrap_or(0);
                if line > 0 {
                    format!("{file}:{line}")
                } else {
                    file
                }
            };
            PopoverRow::new(symbol.clone(), detail)
                .tagged(string(result, "kind"))
                .running(format!("/kg explore {symbol}"))
        })
        .collect();

    let expr = string(data, "expr");
    Some(
        PopoverSpec::new(
            format!("Query: {expr}"),
            "the graph DSL answer, one row per symbol",
        )
        .rows(rows)
        .note(format!("{} result(s)", results.len())),
    )
}
/// `kg def` — one declaration, drawn only when there is a row to act on.
///
/// An unresolved name (or a name with no declaration) is a sentence: the verb
/// prints which name missed and what to do about it, and a window with no rows
/// would be a box that only says "empty".
fn def(data: &Value) -> Option<PopoverSpec> {
    if !data
        .get("resolved")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return None;
    }
    let symbol = string(data, "symbol");
    let definition = data.get("definition").filter(|value| value.is_object())?;

    let kind = string(definition, "kind");
    let mut detail = vec![location(definition)];
    if !kind.is_empty() {
        detail.push(format!("[{kind}]"));
    }
    if let Some(container) = present(definition, "container") {
        detail.push(format!("in {container}"));
    }
    if let Some(source) = preview(definition) {
        detail.push(source);
    }

    let row = PopoverRow::new(symbol.clone(), detail.join(" · "))
        .running(format!("/kg explore {symbol}"));

    Some(
        PopoverSpec::new(
            format!("Definition: {symbol}"),
            "enter opens the whole picture; the snippet itself is printed by the verb",
        )
        .rows(vec![row])
        .button(PopoverButton::run(
            'r',
            "refs",
            format!("/kg refs {symbol}"),
        ))
        .button(PopoverButton::run(
            'c',
            "callers",
            format!("/kg callers {symbol}"),
        ))
        .button(PopoverButton::run(
            'a',
            "callees",
            format!("/kg callees {symbol}"),
        ))
        .button(PopoverButton::run(
            'i',
            "impact",
            format!("/kg impact {symbol}"),
        )),
    )
}
/// `kg callpath` — the chain, top-down, because a path read out of order is not a
/// path.
fn callpath(data: &Value) -> Option<PopoverSpec> {
    if !data
        .get("resolved")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return None;
    }
    let nodes = list(data, "path");
    if nodes.is_empty() {
        return None;
    }

    let rows: Vec<PopoverRow> = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let symbol = string(node, "symbol");
            let kind = string(node, "kind");
            let file = string(node, "file");
            let line = node.get("line").and_then(Value::as_i64).unwrap_or(0);
            let at = if line > 0 {
                format!("{file}:{line}")
            } else {
                file
            };
            // A hop with no declaration is what the graph saw as a mention — the
            // same word `kg refs` uses, so the two lists cannot disagree.
            let label = if kind.is_empty() {
                "mention".to_string()
            } else {
                kind.clone()
            };
            let row = PopoverRow::new(
                format!("{}. {symbol}", index + 1),
                format!("{at}  [{label}]"),
            )
            .running(format!("/kg explore {symbol}"));
            if kind.is_empty() {
                row
            } else {
                row.tagged(kind)
            }
        })
        .collect();

    let from = string(data, "from");
    let to = string(data, "to");
    let hops = data
        .get("hops")
        .and_then(Value::as_i64)
        .unwrap_or(rows.len().saturating_sub(1) as i64);

    Some(
        PopoverSpec::new(
            format!("Call path: {from} → {to}"),
            "read top-down: each row is one hop, and enter explores that hop",
        )
        .rows(rows)
        .note(format!("{hops} hop(s)")),
    )
}
/// `kg hotspots` — ranked files. The score is churn times size, not control-flow
/// complexity, and the subtitle says so because "complexity" invites the other
/// reading.
fn hotspots(data: &Value) -> Option<PopoverSpec> {
    let items = list(data, "hotspots");
    if items.is_empty() {
        return None;
    }

    let rows: Vec<PopoverRow> = items
        .iter()
        .map(|hotspot| {
            let file = string(hotspot, "file");
            let churn = hotspot.get("churn").and_then(Value::as_i64).unwrap_or(0);
            let complexity = hotspot
                .get("complexity")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let score = hotspot.get("score").and_then(Value::as_f64).unwrap_or(0.0);
            // `symbols` is a name list; only its length is useful on one row, and
            // the outline the row opens is where the names are worth reading.
            let symbols = hotspot
                .get("symbols")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0);

            let mut detail =
                format!("score {score:.2} · churn {churn} · {complexity} declaration(s)");
            if symbols > 0 {
                detail.push_str(&format!(" · {symbols} symbol(s)"));
            }
            PopoverRow::new(file.clone(), detail).running(format!("/kg outline {file}"))
        })
        .collect();

    let total = data
        .get("total")
        .and_then(Value::as_i64)
        .unwrap_or(rows.len() as i64);

    Some(
        PopoverSpec::new(
            format!("Hotspots ({})", rows.len()),
            "sqrt(commits × declarations): churn and size, not branch count",
        )
        .rows(rows)
        .note(format!("{total} file(s) ranked")),
    )
}
/// `kg unused-exports` — the tag is the visibility that made it look reachable,
/// which is the reason it is worth a look.
fn unused_exports(data: &Value) -> Option<PopoverSpec> {
    let exports = list(data, "exports");
    if exports.is_empty() {
        return None;
    }

    let rows: Vec<PopoverRow> = exports
        .iter()
        .map(|export| {
            let name = string(export, "name");
            let kind = string(export, "kind");
            let file = string(export, "file");
            let line = export.get("line").and_then(Value::as_i64).unwrap_or(0);
            let visibility = string(export, "visibility");

            let mut detail = if kind.is_empty() {
                format!("{file}:{line}")
            } else {
                format!("{file}:{line} · [{kind}]")
            };
            if !visibility.is_empty() {
                detail.push_str(&format!(" · {visibility}"));
            }
            let row = PopoverRow::new(name.clone(), detail).running(format!("/kg refs {name}"));
            if visibility.is_empty() {
                row
            } else {
                row.tagged(visibility)
            }
        })
        .collect();

    let total = data
        .get("total")
        .and_then(Value::as_i64)
        .unwrap_or(rows.len() as i64);

    Some(
        PopoverSpec::new(
            format!("Unused exports ({})", rows.len()),
            "declared public, reached by nothing outside its own declaration",
        )
        .rows(rows)
        .note(format!(
            "{total} export(s) · enter runs `kg refs` and shows what the count excluded"
        )),
    )
}
/// `kg diff-impact` — each changed symbol with the number of things pointing at
/// it. The reference rows themselves stay in the printed report: a window that
/// interleaved two kinds of row would be read as one list.
fn diff_impact(data: &Value) -> Option<PopoverSpec> {
    let changes = list(data, "changes");
    if changes.is_empty() {
        return None;
    }

    let rows: Vec<PopoverRow> = changes
        .iter()
        .map(|change| {
            let symbol = string(change, "symbol");
            let file = string(change, "path");
            let line = change.get("line").and_then(Value::as_i64).unwrap_or(0);
            let references = change
                .get("references")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0);
            let change_type = string(change, "change_type");

            let row = PopoverRow::new(
                symbol.clone(),
                format!("{file}:{line} · {references} reference(s)"),
            )
            .running(format!("/kg impact {symbol}"));
            if change_type.is_empty() {
                row
            } else {
                row.tagged(change_type)
            }
        })
        .collect();

    let staged = data.get("staged").and_then(Value::as_bool).unwrap_or(false);
    let label = if staged { "staged" } else { "unstaged" };
    let total = data
        .get("total_references")
        .and_then(Value::as_i64)
        .unwrap_or(0);

    Some(
        PopoverSpec::new(
            format!("Diff impact: {label} ({})", rows.len()),
            "each changed symbol, and how much points at it",
        )
        .rows(rows)
        .note(format!(
            "{total} reference(s) behind {} symbol(s)",
            changes.len()
        )),
    )
}
/// The per-language breakdown, shared by `kg index` and an indexed `kg status`.
fn languages(command: &str, data: &Value) -> Option<PopoverSpec> {
    let status = command == "kg.status";
    if status
        && !data
            .get("indexed")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    {
        // Not indexed is a sentence. The verb prints the one line that says so.
        return None;
    }

    let breakdown = list(data, "languages");
    if breakdown.is_empty() {
        return None;
    }

    let rows: Vec<PopoverRow> = breakdown
        .iter()
        .map(|entry| {
            let files = entry.get("files").and_then(Value::as_i64).unwrap_or(0);
            let symbols = entry.get("symbols").and_then(Value::as_i64).unwrap_or(0);
            PopoverRow::new(
                string(entry, "language"),
                format!("{files} file(s) · {symbols} symbol(s)"),
            )
        })
        .collect();

    let mut note = format!(
        "{} file(s) · {} symbol(s) · {} ref(s)",
        data.get("files").and_then(Value::as_i64).unwrap_or(0),
        data.get("symbols").and_then(Value::as_i64).unwrap_or(0),
        data.get("references").and_then(Value::as_i64).unwrap_or(0)
    );
    if status {
        let stale = data.get("stale_files").and_then(Value::as_i64).unwrap_or(0);
        if stale > 0 {
            note.push_str(&format!(" · {stale} file(s) changed since the index"));
        }
    }

    let where_ = present(data, "path").or_else(|| present(data, "root"));
    let subtitle = match where_ {
        Some(path) if status => format!("graph at {path}"),
        Some(path) => format!("indexed {path}"),
        None => "as the graph reports it".to_string(),
    };

    let mut spec = PopoverSpec::new(
        format!(
            "{} ({})",
            if status {
                "Languages"
            } else {
                "Indexed languages"
            },
            rows.len()
        ),
        subtitle,
    )
    .rows(rows)
    .note(note);
    spec = if status {
        spec.button(PopoverButton::run('x', "index", "/kg index"))
    } else {
        spec.button(PopoverButton::run('s', "status", "/kg status"))
    };
    Some(spec)
}
