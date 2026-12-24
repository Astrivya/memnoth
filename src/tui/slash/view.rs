/// The command as a person types it: everything before the first placeholder or
/// flag. `/vault link <source> <target> --reason <why>` is the command
/// `/vault link` with four answers still missing, and the list shows the first
/// part because that is the part you pick.
pub(crate) fn display_name(command: &str) -> &str {
    let mut cut = None;
    let mut offset = 0usize;
    for token in command.split(' ') {
        if token.starts_with(['<', '[', '-']) {
            cut = Some(offset.saturating_sub(1));
            break;
        }
        offset += token.len() + 1;
    }
    match cut {
        Some(end) if end > 0 => &command[..end],
        _ => command,
    }
}
/// What a command expects after its name.
///
/// The usage string lives in one of two places: in the command itself
/// (`/vault history <name>`) or, more often, at the end of the description
/// (`Every version of one belief - /vault history <name>`). Reading both keeps
/// one source of truth — the registry — and no second list to drift.
fn usage_of(item: &PaletteItem) -> String {
    let name = display_name(&item.command);
    let tail = item.command[name.len()..].trim();
    if !tail.is_empty() {
        return tail.to_string();
    }
    if let Some(at) = item.description.rfind(" - ")
        && item.description[at + 3..].starts_with(name)
    {
        return item.description[at + 3 + name.len()..].trim().to_string();
    }
    String::new()
}
/// Whether the command projection has a deeper path below `parent`.
fn has_children(items: &[PaletteItem], parent: &str) -> bool {
    let parent = format!("/{}", parent.trim_start_matches('/'));
    items
        .iter()
        .any(|item| display_name(&item.command).starts_with(&format!("{parent} ")))
}
/// Files and directories under the prefix being typed, for a path argument.
///
/// One directory, not a walk: a completion is a menu, and a menu that takes a
/// second to appear is worse than one that shows the neighbours.
fn path_rows(word: &str, root: &std::path::Path) -> Vec<Row> {
    // `/cd ..` is the common case and needs no listing at all: the parent is
    // always there to offer. Scanning the session root's parent for a
    // two-dot prefix that matches nothing was pure per-keystroke lag.
    if word == ".." {
        return vec![Row {
            name: "..".to_string(),
            description: "parent directory".to_string(),
            hits: Vec::new(),
        }];
    }
    let (dir, prefix) = match word.rfind(['/', '\\']) {
        Some(at) => (&word[..=at], &word[at + 1..]),
        None => ("", word),
    };
    let base = if dir.is_empty() {
        let root = if root.as_os_str().is_empty() {
            std::path::Path::new(".")
        } else {
            root
        };
        root.to_path_buf()
    } else {
        root.join(dir)
    };
    let Ok(entries) = std::fs::read_dir(&base) else {
        return Vec::new();
    };
    let mut rows: Vec<(bool, Row)> = Vec::new();
    // Bound the scan itself, not just the matches: a prefix that matches
    // almost nothing (`..`, `.x`) must not walk a ten-thousand-entry
    // directory on every keystroke before giving up.
    let mut examined = 0usize;
    for entry in entries.flatten() {
        examined += 1;
        if examined > 512 {
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        // A dotfile only when it is asked for by name: the list is a menu of
        // what is next, not a dump of everything.
        if name.starts_with('.') && !prefix.starts_with('.') {
            continue;
        }
        if !name.to_lowercase().starts_with(&prefix.to_lowercase()) {
            continue;
        }
        let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        rows.push((
            is_dir,
            Row {
                name: format!("{dir}{name}{}", if is_dir { "/" } else { "" }),
                description: String::new(),
                hits: Vec::new(),
            },
        ));
        if rows.len() >= 32 {
            break;
        }
    }
    // Directories first: the next keystroke usually goes into one.
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    rows.into_iter().map(|(_, row)| row).collect()
}
/// The flags this command still takes, with the value each expects.
fn flag_rows(args: &[String], word: &str) -> Vec<Row> {
    // A value that does not start with `-` is not a flag being typed, so a flag
    // would only be in the way of it.
    if !word.is_empty() && !word.starts_with('-') {
        return Vec::new();
    }
    args.iter()
        .filter_map(|arg| {
            let inner = arg.trim_matches(['[', ']']);
            let (flag, value) = match inner.split_once(' ') {
                Some((flag, value)) => (flag, value.trim_matches(['<', '>'])),
                None => (inner, ""),
            };
            if !flag.starts_with('-') || !flag.starts_with(word) {
                return None;
            }
            Some(Row {
                name: flag.to_string(),
                description: value.to_string(),
                hits: Vec::new(),
            })
        })
        .collect()
}
