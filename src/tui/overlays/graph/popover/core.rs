impl PopoverAction {
    /// The line, for the footer and for the tests.
    pub fn describe(&self) -> String {
        match self {
            PopoverAction::Run(line) => line.clone(),
            PopoverAction::Open(url) => url.clone(),
        }
    }
}
impl PopoverRow {
    /// A row that can be selected.
    pub fn new(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            detail: detail.into(),
            tag: None,
            action: None,
            shortcut: None,
            header: false,
        }
    }

    /// A section divider.
    pub fn section(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            detail: String::new(),
            tag: None,
            action: None,
            shortcut: None,
            header: true,
        }
    }

    /// Add the chip.
    pub fn tagged(mut self, tag: impl Into<String>) -> Self {
        self.tag = Some(tag.into());
        self
    }

    /// Make Enter run this line.
    pub fn running(mut self, line: impl Into<String>) -> Self {
        self.action = Some(PopoverAction::Run(line.into()));
        self
    }

    /// Attach a row-scoped action that never runs implicitly on Enter.
    pub fn shortcut(mut self, button: PopoverButton) -> Self {
        self.shortcut = Some(button);
        self
    }
}
impl PopoverButton {
    /// A button that runs a `/verb` line.
    pub fn run(key: char, label: impl Into<String>, line: impl Into<String>) -> Self {
        Self {
            key,
            label: label.into(),
            action: PopoverAction::Run(line.into()),
        }
    }

    /// A button that opens a URL.
    pub fn open(key: char, label: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            key,
            label: label.into(),
            action: PopoverAction::Open(url.into()),
        }
    }
}
impl PopoverSpec {
    pub fn new(title: impl Into<String>, subtitle: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: subtitle.into(),
            ..Self::default()
        }
    }

    pub fn rows(mut self, rows: Vec<PopoverRow>) -> Self {
        self.rows = rows;
        self
    }

    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    pub fn button(mut self, button: PopoverButton) -> Self {
        self.buttons.push(button);
        self
    }

    /// One selectable row worth opening a window for?
    ///
    /// A window over nothing is worse than a sentence: `no keys yet` inside a
    /// modal is a box that has to be closed before work can continue.
    pub fn has_content(&self) -> bool {
        self.rows.iter().any(|row| !row.header)
    }

    /// The transcript line that stands in for the full table.
    ///
    /// The window is the answer; this says what it is showing, so the session
    /// file still reads as a conversation.
    pub fn transcript_line(&self) -> String {
        let body = match self.note.as_deref() {
            Some(note) => note.to_string(),
            None => format!(
                "{} rows",
                self.rows.iter().filter(|row| !row.header).count()
            ),
        };
        format!("{} · {body}", self.title.to_lowercase())
    }
}
impl PopoverOverlay {
    pub fn new(spec: PopoverSpec) -> Self {
        let selected = first_row(&spec.rows);
        Self {
            visible: false,
            spec,
            selected,
            scroll: 0,
            viewport: 0,
            status: None,
        }
    }

    /// The window a verb's answer opens, or `None` when a sentence is the honest
    /// rendering.
    ///
    /// Dispatched on the dotted command name — the same string a script branches
    /// on — so a verb that gains rows here cannot silently disagree with the verb
    /// that produced them.
    pub fn for_answer(command: &str, data: &Value) -> Option<PopoverSpec> {
        spec_for(command, data).filter(PopoverSpec::has_content)
    }

    fn move_to(&mut self, index: usize, height: usize) {
        self.selected = index;
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if height > 0 && self.selected >= self.scroll + height {
            self.scroll = self.selected + 1 - height;
        }
        self.status = None;
    }

    fn act(&mut self, action: PopoverAction, app: &mut App) -> OverlayAction {
        match action {
            PopoverAction::Run(line) => {
                app.input = line;
                app.cursor = app.input.chars().count();
                app.pending_submit = true;
                OverlayAction::Close
            }
            PopoverAction::Open(url) => match crate::auth::open_browser(&url) {
                Ok(()) => {
                    self.status = Some(format!("opened {url}"));
                    OverlayAction::None
                }
                Err(error) => {
                    // The browser is not guaranteed: no `xdg-open`, no display.
                    // The URL is still the useful part, so it stays on screen.
                    self.status = Some(format!("could not open a browser ({error}) — {url}"));
                    OverlayAction::None
                }
            },
        }
    }

    /// The line the footer button for the selected row describes.
    fn selected_action(&self) -> Option<&PopoverAction> {
        self.spec
            .rows
            .get(self.selected)
            .filter(|row| !row.header)
            .and_then(|row| row.action.as_ref())
    }

    /// The footer, as chips.
    fn footer(&self) -> Line<'static> {
        let t = tokens();
        let mut spans: Vec<Span<'static>> = Vec::new();
        let chip = |text: String, enabled: bool| {
            Span::styled(
                format!(" {text} "),
                if enabled {
                    selected_ink()
                } else {
                    Style::default().fg(t.muted).add_modifier(Modifier::DIM)
                },
            )
        };

        match self.spec.rows.get(self.selected).filter(|row| !row.header) {
            Some(row) => {
                let (label, enabled) = match &row.action {
                    Some(PopoverAction::Run(_)) => ("run", true),
                    Some(PopoverAction::Open(_)) => ("open", true),
                    None if row.shortcut.is_some() => ("inspect", true),
                    None => ("nothing to run", false),
                };
                spans.push(chip(format!("enter {label}"), enabled));
                if let Some(button) = &row.shortcut {
                    spans.push(Span::raw(" "));
                    spans.push(chip(format!("{} {}", button.key, button.label), true));
                }
            }
            None => spans.push(chip("⏎ —".to_string(), false)),
        }
        for button in &self.spec.buttons {
            spans.push(Span::raw(" "));
            spans.push(chip(format!("{} {}", button.key, button.label), true));
        }
        spans.push(Span::raw(" "));
        spans.push(chip("esc close".to_string(), true));
        Line::from(spans)
    }
}
/// One verb's answer as a window, or `None` when prose is the right rendering.
///
/// Only the verbs whose answer is *a list of things* are here. A status line, a
/// diff, a token minted once: those stay text, because a window around one line
/// is a modal for no reason.
pub fn spec_for(command: &str, data: &Value) -> Option<PopoverSpec> {
    match command {
        "teams.list" => Some(teams_list(data)),
        "teams.members" => Some(teams_members(data)),
        "keys.list" => Some(keys_list(data)),
        "org.members" => Some(org_members(data)),
        "org.invites" => Some(org_invites(data)),
        "billing.plan" => Some(billing_plan(data)),
        "billing.limits" => Some(billing_limits(data)),
        "billing.invoices" => Some(billing_invoices(data)),
        "kg.refs" => Some(refs(data)),
        "kg.impact" => Some(impact(data)),
        "kg.callers" => Some(hits_window(data, "kg.callers", "Callers", "callers")),
        "kg.callees" => Some(hits_window(data, "kg.callees", "Callees", "callees")),
        "kg.search" => Some(search(data)),
        "kg.dead_code" => Some(dead_code(data)),
        // The families that live in their own module, then the shape every other
        // verb already answers with. A verb with a bespoke spec keeps it; a verb
        // that only has rows gets the generic window, which draws its own fields
        // and offers its own follow-ups instead of dumping a table into chat.
        other => {
            crate::tui::overlays::popover_specs::spec(other, data).or_else(|| generic(other, data))
        }
    }
}
/// Prefix a heading with the verb it came from, so a window is never anonymous.
pub(crate) fn heading(command: &str) -> String {
    let word = command
        .rsplit('.')
        .next()
        .unwrap_or(command)
        .replace('_', " ");
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => command.to_string(),
    }
}
/// The follow-ups a verb named, as footer buttons.
///
/// `next_commands` is the verb's own list of what to do next, so these chips are
/// the CLI's advice rather than the window's guess. Digits are used as keys
/// because `j`/`k`/`g`/`G` are navigation here.
fn follows(data: &Value) -> Vec<PopoverButton> {
    let mut buttons = Vec::new();
    for (index, line) in crate::output::next_commands(data).into_iter().enumerate() {
        if index >= 6 {
            break;
        }
        let key = char::from_digit((index + 1) as u32, 10).unwrap_or('0');
        if buttons
            .iter()
            .any(|button: &PopoverButton| button.key == key)
        {
            continue;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let label = match line.strip_prefix("memnoth ") {
            Some(rest) => format!("/{rest}"),
            None => line.to_string(),
        };
        let label = if label.chars().count() > 22 {
            let cut: String = label.chars().take(21).collect();
            format!("{cut}…")
        } else {
            label
        };
        buttons.push(PopoverButton::run(key, label, line));
    }
    buttons
}
/// Whether a string is worth offering as a symbol to explore.
fn symbol_like(text: &str) -> bool {
    !text.is_empty()
        && text.chars().count() <= 80
        && !text.contains('/')
        && !text.contains(' ')
        && !text.ends_with('.')
}
/// Any verb's list, drawn from the machine shape the verb already answers with.
///
/// This is a fallback, not a second implementation: the rows are the verb's own
/// fields, and the buttons are the follow-ups the verb itself names. A verb whose
/// answer has no list of objects stays text — a window around one line is a modal
/// for no reason.
fn generic(command: &str, data: &Value) -> Option<PopoverSpec> {
    let object = data.as_object()?;
    let (_, items) = object
        .iter()
        .filter_map(|(key, value)| value.as_array().map(|items| (key, items)))
        .filter(|(_, items)| items.iter().any(Value::is_object))
        .max_by_key(|(_, items)| items.len())?;

    let rows: Vec<PopoverRow> = items
        .iter()
        .filter_map(|item| {
            if !item.is_object() {
                return None;
            }
            let title = first_field(
                item,
                &[
                    "name", "symbol", "title", "path", "file", "command", "id", "email", "branch",
                ],
            )?;
            let mut parts: Vec<String> = Vec::new();
            if let Some(kind) = first_field(
                item,
                &[
                    "kind",
                    "change_type",
                    "status",
                    "source",
                    "scope",
                    "coverage_type",
                ],
            ) {
                parts.push(kind);
            }
            if let Some(where_) = first_field(item, &["path", "file", "branch", "dir"])
                .filter(|value| *value != title)
            {
                let line = item.get("line").and_then(Value::as_i64);
                parts.push(match line {
                    Some(line) if line > 0 => format!("{where_}:{line}"),
                    _ => where_,
                });
            }
            if let Some(count) = item
                .get("count")
                .or_else(|| item.get("total"))
                .and_then(Value::as_i64)
            {
                parts.push(count.to_string());
            }
            let mut row = PopoverRow::new(title.clone(), parts.join(" · "));
            if command.starts_with("kg.") && symbol_like(&title) {
                row = row.running(format!("/kg explore {title}"));
            }
            Some(row)
        })
        .collect();

    if rows.is_empty() {
        return None;
    }

    let mut spec = PopoverSpec::new(
        format!("{} ({})", heading(command), rows.len()),
        format!("from {command}"),
    )
    .rows(rows);

    if data
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        spec = spec.note("truncated — narrow the query for the rest");
    }
    for button in follows(data) {
        spec = spec.button(button);
    }
    Some(spec)
}
/// The follow-ups a verb named, for a bespoke spec's footer.
pub(crate) fn follow_buttons(data: &Value) -> Vec<PopoverButton> {
    follows(data)
}
/// `3 members · 2 projects`, skipping the zeroes.
fn counts(pairs: &[(i64, &str)]) -> String {
    pairs
        .iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, noun)| format!("{count} {noun}"))
        .collect::<Vec<_>>()
        .join(" · ")
}
fn teams_members(data: &Value) -> PopoverSpec {
    let team = data.get("team").cloned().unwrap_or(Value::Null);
    let name = string(&team, "name");
    let mut rows = Vec::new();

    let members = list(data, "members");
    rows.push(PopoverRow::section(format!("people ({})", members.len())));
    rows.extend(members.iter().map(|member| {
        let role = string(member, "org_role");
        let mut detail = present(member, "email").unwrap_or_default();
        if !role.is_empty() {
            detail.push_str(&format!(" · {role}"));
        }
        PopoverRow::new(
            present(member, "name").unwrap_or_else(|| string(member, "user_id")),
            detail,
        )
    }));

    let projects = list(data, "projects");
    rows.push(PopoverRow::section(format!(
        "projects ({})",
        projects.len()
    )));
    rows.extend(projects.iter().map(|project| {
        PopoverRow::new(
            string(project, "name"),
            format!("access {}", string(project, "level")),
        )
    }));

    let note = if data
        .get("can_manage")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        "you can manage this team".to_string()
    } else {
        "read-only: managing this team needs an org admin".to_string()
    };
    PopoverSpec::new(
        format!("Team: {}", if name.is_empty() { "?" } else { &name }),
        "everyone on it, and what it reaches",
    )
    .rows(rows)
    .note(note)
    .button(PopoverButton::open(
        'u',
        "console",
        crate::context::console_url("teams"),
    ))
}
fn org_members(data: &Value) -> PopoverSpec {
    let members = list(data, "members");
    let rows = members
        .iter()
        .map(|member| {
            let mut detail = present(member, "email").unwrap_or_else(|| string(member, "user_id"));
            detail.push_str(&format!(" · {}", string(member, "role")));
            if let Some(joined) = present(member, "joined_at") {
                detail.push_str(&format!(" · since {joined}"));
            }
            let mut row = PopoverRow::new(
                present(member, "name").unwrap_or_else(|| "unnamed".to_string()),
                detail,
            );
            if member
                .get("primary")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                row = row.tagged("owner");
            }
            row
        })
        .collect::<Vec<_>>();

    PopoverSpec::new(format!("Members ({})", rows.len()), "the org's roster")
        .rows(rows)
        .button(PopoverButton::open(
            'u',
            "console",
            crate::context::console_url("org"),
        ))
}
fn org_invites(data: &Value) -> PopoverSpec {
    let invites = list(data, "invites");
    let rows = invites
        .iter()
        .map(|invite| {
            let mut detail = format!(
                "{} · expires {}",
                string(invite, "role"),
                string(invite, "expires_at")
            );
            if let Some(by) = present(invite, "invited_by_email") {
                detail.push_str(&format!(" · by {by}"));
            }
            PopoverRow::new(string(invite, "email"), detail).tagged("pending")
        })
        .collect::<Vec<_>>();

    PopoverSpec::new(
        format!("Pending invites ({})", rows.len()),
        "nobody has accepted these yet",
    )
    .rows(rows)
    .button(PopoverButton::run('i', "invite", "/org invite"))
    .button(PopoverButton::open(
        'u',
        "console",
        crate::context::console_url("org"),
    ))
}
/// Money in this file is micro-units, as the control plane reports it.
fn money(micros: i64) -> String {
    format!("${:.2}", micros as f64 / 1_000_000.0)
}
fn billing_plan(data: &Value) -> PopoverSpec {
    let org = data.get("org").cloned().unwrap_or(Value::Null);
    let mut rows = Vec::new();
    if let Some(plan) = present(&org, "plan") {
        rows.push(PopoverRow::new("plan", plan));
    }
    if let Some(role) = present(&org, "role") {
        rows.push(PopoverRow::new("your role", role));
    }
    rows.push(PopoverRow::new(
        "seats",
        format!(
            "{} of {}",
            present(&org, "seats_used").unwrap_or_else(|| "0".into()),
            present(&org, "seats").unwrap_or_else(|| "unlimited".into())
        ),
    ));
    rows.push(PopoverRow::new(
        "people",
        format!(
            "{} members",
            present(&org, "member_count").unwrap_or_else(|| "0".into())
        ),
    ));

    if let Some(credits) = data.get("credits").filter(|value| !value.is_null()) {
        let balance = credits
            .get("balance_micros")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        rows.push(PopoverRow::new("credit balance", money(balance)));
        let burned = credits
            .get("burned_micros")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let window = credits
            .get("window_days")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if window > 0 {
            rows.push(PopoverRow::new(
                format!("spent (last {window} days)"),
                money(burned),
            ));
        }
    }

    PopoverSpec::new(
        format!(
            "Plan: {}",
            present(&org, "name").unwrap_or_else(|| "this org".into())
        ),
        "as the control plane reports it",
    )
    .rows(rows)
    .button(PopoverButton::open(
        'u',
        "usage",
        crate::context::console_url("usage"),
    ))
}
fn billing_limits(data: &Value) -> PopoverSpec {
    let quotas = data.get("quotas").cloned().unwrap_or(Value::Null);
    let mut rows = vec![
        PopoverRow::new(
            "seats",
            format!(
                "{} of {}",
                present(&quotas, "seats_used").unwrap_or_else(|| "0".into()),
                present(&quotas, "seats").unwrap_or_else(|| "unlimited".into())
            ),
        ),
        PopoverRow::new(
            "members",
            present(&quotas, "member_count").unwrap_or_else(|| "0".into()),
        ),
        PopoverRow::new(
            "teams",
            present(&quotas, "team_count").unwrap_or_else(|| "0".into()),
        ),
        PopoverRow::new(
            "projects",
            present(&quotas, "project_count").unwrap_or_else(|| "0".into()),
        ),
    ];
    if let Some(credits) = data.get("credits").filter(|value| !value.is_null()) {
        rows.push(PopoverRow::new(
            "credit balance",
            money(
                credits
                    .get("balance_micros")
                    .and_then(Value::as_i64)
                    .unwrap_or(0),
            ),
        ));
        let expiring = credits
            .get("expiring_micros")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if expiring > 0 {
            rows.push(PopoverRow::new("expiring soon", money(expiring)));
        }
    }

    PopoverSpec::new("Quotas", "what this deployment counts")
        .rows(rows)
        .note("this deployment reports no request or token rate limits")
        .button(PopoverButton::open(
            'u',
            "usage",
            crate::context::console_url("usage"),
        ))
}
fn billing_invoices(data: &Value) -> PopoverSpec {
    let mut rows = Vec::new();
    if let Some(credits) = data.get("credits").filter(|value| !value.is_null()) {
        rows.push(PopoverRow::new(
            "balance",
            money(
                credits
                    .get("balance_micros")
                    .and_then(Value::as_i64)
                    .unwrap_or(0),
            ),
        ));
        let burned = credits
            .get("burned_micros")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let window = credits
            .get("window_days")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if window > 0 {
            rows.push(PopoverRow::new(
                format!("spent (last {window} days)"),
                money(burned),
            ));
        }
        let expiring = credits
            .get("expiring_micros")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if expiring > 0 {
            let mut detail = money(expiring);
            if let Some(at) = present(credits, "next_expiry_at") {
                detail.push_str(&format!(" · {at}"));
            }
            rows.push(PopoverRow::new("expiring", detail));
        }
        if credits
            .get("demo")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            rows.push(PopoverRow::new("demo", "credits are simulated"));
        }
    }
    let url = present(data, "billing_url").unwrap_or_else(|| crate::context::console_url("usage"));

    PopoverSpec::new("Billing", "invoices live in the console")
        .rows(rows)
        .button(PopoverButton::open('u', "console", url))
}
fn refs(data: &Value) -> PopoverSpec {
    let symbol = string(data, "symbol");
    let references = list(data, "references");
    let calls = references.iter().filter(|hit| is_call(hit)).count();
    let rows: Vec<PopoverRow> = references.iter().map(hit_row).collect();

    let note = if data
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        format!(
            "{calls} call-shaped of {} shown · list truncated",
            references.len()
        )
    } else {
        format!("{calls} call-shaped of {}", references.len())
    };
    PopoverSpec::new(
        format!("Refs: {symbol}"),
        "call = the line calls it · mention = a type, a re-export, prose",
    )
    .rows(rows)
    .note(note)
    .button(PopoverButton::run('d', "def", format!("/kg def {symbol}")))
    .button(PopoverButton::run(
        'i',
        "impact",
        format!("/kg impact {symbol}"),
    ))
}
fn is_call(hit: &Value) -> bool {
    hit.get("call_shaped")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}
fn impact(data: &Value) -> PopoverSpec {
    let symbol = string(data, "symbol");
    let mut rows = Vec::new();

    let definitions = list(data, "definitions");
    if !definitions.is_empty() {
        rows.push(PopoverRow::section(format!(
            "definitions ({})",
            definitions.len()
        )));
        rows.extend(definitions.iter().map(hit_row));
    }

    let references = list(data, "references");
    rows.push(PopoverRow::section(format!(
        "references ({} direct · {} second-hop)",
        data.get("references_direct")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        data.get("references_transitive")
            .and_then(Value::as_i64)
            .unwrap_or(0)
    )));
    rows.extend(references.iter().map(hit_row));

    let mut note = format!(
        "{} files · {} call-shaped",
        data.get("files").and_then(Value::as_i64).unwrap_or(0),
        references.iter().filter(|hit| is_call(hit)).count()
    );
    let tests = list(data, "tests");
    if !tests.is_empty() {
        note.push_str(&format!(" · {} test files", tests.len()));
    }
    if data
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        note.push_str(" · truncated");
    }

    PopoverSpec::new(format!("Impact: {symbol}"), "what a change here reaches")
        .rows(rows)
        .note(note)
        .button(PopoverButton::run('d', "def", format!("/kg def {symbol}")))
        .button(PopoverButton::run(
            'r',
            "refs",
            format!("/kg refs {symbol}"),
        ))
}
fn dead_code(data: &Value) -> PopoverSpec {
    let exports = list(data, "exports");
    let rows = exports
        .iter()
        .map(|export| {
            let name = string(export, "name");
            let mut detail = format!("{}:{}", string(export, "file"), string(export, "line"));
            if export
                .get("is_public")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                detail.push_str(" · public");
            }
            PopoverRow::new(name.clone(), detail)
                .tagged(string(export, "kind"))
                .running(format!("/kg def {name}"))
        })
        .collect::<Vec<_>>();

    PopoverSpec::new(
        format!("Dead code ({})", rows.len()),
        "nothing outside the declaring file reaches these",
    )
    .rows(rows)
    .note("a `pub mod` used only inside its own file still counts as an export")
}
