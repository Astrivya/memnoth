/// The same claim for the invite's link and code.
fn invite_explanation(done: bool) -> &'static str {
    if done {
        "The link and the code are in this box, and nowhere else."
    } else {
        "One invite per address; the role is the org role it carries."
    }
}
impl Form {
    fn new(labels: &'static [&'static str], placeholders: &'static [&'static str]) -> Self {
        Self {
            labels,
            placeholders,
            values: vec![String::new(); labels.len()],
            focus: 0,
        }
    }

    /// A form with what the person already typed on the command line, so
    /// `/keys create --name laptop` does not ask for the laptop again.
    fn seeded(
        labels: &'static [&'static str],
        placeholders: &'static [&'static str],
        seeds: &[Option<String>],
    ) -> Self {
        let mut form = Self::new(labels, placeholders);
        for (index, seed) in seeds.iter().enumerate() {
            if let Some(value) = seed {
                form.set(index, value.trim());
            }
        }
        form
    }

    fn value(&self, index: usize) -> &str {
        self.values.get(index).map(String::as_str).unwrap_or("")
    }

    /// The value without the spaces someone typed around it: `name` is a label,
    /// and a label that starts with a space is one nobody can match later.
    fn trimmed(&self, index: usize) -> &str {
        self.value(index).trim()
    }

    /// An empty field is absent, never a default of this screen's invention.
    fn optional(&self, index: usize) -> Option<String> {
        let value = self.trimmed(index);
        (!value.is_empty()).then(|| value.to_string())
    }

    fn insert(&mut self, ch: char) {
        if let Some(slot) = self.values.get_mut(self.focus) {
            slot.push(ch);
        }
    }

    fn backspace(&mut self) {
        if let Some(slot) = self.values.get_mut(self.focus) {
            slot.pop();
        }
    }

    fn next(&mut self) {
        if !self.values.is_empty() {
            self.focus = (self.focus + 1) % self.values.len();
        }
    }

    fn previous(&mut self) {
        if !self.values.is_empty() {
            self.focus = (self.focus + self.values.len() - 1) % self.values.len();
        }
    }

    fn set(&mut self, index: usize, value: &str) {
        if let Some(slot) = self.values.get_mut(index) {
            *slot = value.to_string();
        }
    }

    fn label_width(&self) -> usize {
        self.labels
            .iter()
            .map(|label| label.chars().count())
            .max()
            .unwrap_or(0)
    }

    /// The fields, with the focused label accented and an empty one showing what
    /// belongs there instead of an empty gap.
    fn lines(&self) -> Vec<Line<'static>> {
        let t = tokens();
        let width = self.label_width();
        self.labels
            .iter()
            .enumerate()
            .map(|(index, label)| {
                let focused = index == self.focus;
                let value = self.value(index);
                let (shown, value_style) = if value.is_empty() {
                    (
                        self.placeholders
                            .get(index)
                            .copied()
                            .unwrap_or("")
                            .to_string(),
                        Style::default().fg(t.muted),
                    )
                } else {
                    (value.to_string(), Style::default().fg(t.text))
                };
                let label_style = field_label_style(focused, t);
                Line::from(vec![
                    Span::styled(format!("{label:<width$}  "), label_style),
                    Span::styled(shown, value_style),
                ])
            })
            .collect()
    }
}
impl KeyCreateOverlay {
    pub fn new() -> Self {
        Self::seeded(None, None, None, None, false)
    }

    /// Opened from `/keys create …`, with whatever flags were already typed.
    pub fn seeded(
        name: Option<String>,
        scope: Option<String>,
        project: Option<String>,
        expires_in_days: Option<i64>,
        never_expires: bool,
    ) -> Self {
        Self {
            visible: false,
            form: Form::seeded(
                KEY_LABELS,
                KEY_PLACEHOLDERS,
                &[
                    name,
                    scope,
                    project,
                    expires_in_days
                        .map(|days| days.to_string())
                        .or_else(|| never_expires.then(|| "never".to_string())),
                ],
            ),
            stage: Stage::Form,
            note: None,
            ctx: None,
            pending: None,
            done: None,
        }
    }

    /// True while the secret is on screen. The transcript must never be able to
    /// say the same, which is why this is a state and not a string elsewhere.
    #[cfg(test)]
    fn has_secret(&self) -> bool {
        self.done.is_some()
    }

    /// The request the form describes, or the one thing wrong with it.
    ///
    /// Only what was typed is sent: every empty field stays `None` so the server
    /// picks its own default, which is the difference between a key with the
    /// authority the person asked for and one with the authority this screen
    /// guessed.
    fn request(&self) -> Result<CreateKeyRequest, String> {
        let scope = self.form.trimmed(1);
        if !scope.is_empty() && !matches!(scope, "read" | "write" | "admin") {
            return Err(
                "scope must be read, write or admin — leave it empty for the server's default"
                    .to_string(),
            );
        }

        let (expires_in_days, never_expires) = match self.form.trimmed(3) {
            "" => (None, false),
            typed if typed.eq_ignore_ascii_case("never") => (None, true),
            typed => (
                Some(
                    typed
                        .parse::<i64>()
                        .ok()
                        .filter(|days| *days > 0)
                        .ok_or_else(|| {
                            format!(
                                "expires must be a positive whole number of days or never, not {typed:?}"
                            )
                        })?,
                ),
                false,
            ),
        };

        Ok(CreateKeyRequest {
            name: self.form.optional(0),
            scope: self.form.optional(1),
            project_id: self.form.optional(2),
            expires_in_days,
            never_expires,
        })
    }

    fn submit(&mut self, _app: &mut App) {
        if self.stage == Stage::Working {
            return;
        }
        let request = match self.request() {
            Ok(request) => request,
            Err(message) => {
                self.note = Some(message);
                return;
            }
        };
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some(
                "this screen has no workspace context, so it cannot reach the cloud".to_string(),
            );
            return;
        };

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<KeyDone> {
                let client = crate::cloud::signed_in_client(&ctx)?;
                let response = client.create_key(request)?;
                Ok(KeyDone {
                    id: response.key.id,
                    name: response.key.name,
                    prefix: response.key.prefix,
                    scope: response.key.scope,
                    project_id: response.key.project_id,
                    expires_at: response.key.expires_at,
                    token: response.token,
                })
            })();
            let _ = tx.send(result.map_err(|error| format!("{error:#}")));
        });

        self.pending = Some(rx);
        self.stage = Stage::Working;
        self.note = None;
    }

    /// The result: what was minted, and the secret in its own box.
    fn done_lines(&self) -> Vec<Line<'static>> {
        let Some(done) = &self.done else {
            return Vec::new();
        };
        let t = tokens();
        let name = if done.name.trim().is_empty() {
            done.id.clone()
        } else {
            done.name.clone()
        };
        let project = done
            .project_id
            .clone()
            .unwrap_or_else(|| "org-wide".to_string());
        let expires = done
            .expires_at
            .clone()
            .unwrap_or_else(|| "never".to_string());
        vec![
            Line::from(vec![
                Span::styled("minted   ", Style::default().fg(t.muted)),
                Span::styled(name, Style::default().fg(t.text)),
            ]),
            Line::from(vec![
                Span::styled("prefix   ", Style::default().fg(t.muted)),
                Span::styled(done.prefix.clone(), Style::default().fg(t.text)),
            ]),
            Line::from(vec![
                Span::styled("scope    ", Style::default().fg(t.muted)),
                Span::styled(done.scope.clone(), Style::default().fg(t.text)),
            ]),
            Line::from(vec![
                Span::styled("project  ", Style::default().fg(t.muted)),
                Span::styled(project, Style::default().fg(t.text)),
            ]),
            Line::from(vec![
                Span::styled("expires  ", Style::default().fg(t.muted)),
                Span::styled(expires, Style::default().fg(t.text)),
            ]),
        ]
    }

    fn secret_lines(&self) -> Vec<Line<'static>> {
        match &self.done {
            Some(done) => vec![Line::from(Span::styled(
                done.token.clone(),
                Style::default()
                    .fg(tokens().text)
                    .add_modifier(Modifier::BOLD),
            ))],
            None => Vec::new(),
        }
    }

    fn outcome_note(&self) -> String {
        "Shown once: the server keeps only a hash. This screen is not written to the transcript; \
         esc closes it and the secret is gone."
            .to_string()
    }

    fn apply_pending(&mut self, app: &mut App) {
        let Some(rx) = &self.pending else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(done)) => {
                // The transcript names what exists, never the credential.
                let label = if done.name.trim().is_empty() {
                    done.prefix.clone()
                } else {
                    format!("{} ({})", done.name, done.prefix)
                };
                app.push(
                    EntryRole::Info,
                    format!("minted a key: {label} — the secret is in the overlay only"),
                );
                self.done = Some(done);
                self.pending = None;
                self.stage = Stage::Done;
            }
            Ok(Err(message)) => {
                self.note = Some(message);
                self.pending = None;
                self.stage = Stage::Form;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                // A thread that ended without sending is a bug, and reporting it
                // as a failed mint is better than a form stuck on "working".
                self.note = Some("the mint stopped without an answer".to_string());
                self.pending = None;
                self.stage = Stage::Form;
            }
        }
    }
}
impl InviteOverlay {
    pub fn new() -> Self {
        Self::seeded(None, None)
    }

    /// Opened from `/org invite someone@example.com`, with the address typed.
    pub fn seeded(email: Option<String>, role: Option<String>) -> Self {
        Self {
            visible: false,
            form: Form::seeded(INVITE_LABELS, INVITE_PLACEHOLDERS, &[email, role]),
            stage: Stage::Form,
            note: None,
            ctx: None,
            pending: None,
            done: None,
        }
    }

    /// True while the invite is on screen; the transcript must not echo it.
    #[cfg(test)]
    fn has_secret(&self) -> bool {
        self.done.is_some()
    }

    /// The address and role, or the one thing wrong with them.
    fn request(&self) -> Result<(String, Option<String>), String> {
        let email = self.form.trimmed(0);
        if email.is_empty() {
            return Err("an email address is required".to_string());
        }
        if !email.contains('@') {
            // The same test the server applies. Catching it here keeps the form
            // open with the typo in front of the person instead of a 400.
            return Err(format!("{email:?} is not an address — it needs an @"));
        }

        let role = self.form.trimmed(1);
        if !role.is_empty() && !matches!(role, "owner" | "admin" | "member") {
            return Err(
                "role must be owner, admin or member — leave it empty for the server's default"
                    .to_string(),
            );
        }

        Ok((email.to_string(), self.form.optional(1)))
    }

    fn submit(&mut self, _app: &mut App) {
        if self.stage == Stage::Working {
            return;
        }
        let (email, role) = match self.request() {
            Ok(parsed) => parsed,
            Err(message) => {
                self.note = Some(message);
                return;
            }
        };
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some(
                "this screen has no workspace context, so it cannot reach the cloud".to_string(),
            );
            return;
        };

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<InviteDone> {
                let client = crate::cloud::signed_in_client(&ctx)?;
                let created = client.create_invite(&email, role.as_deref())?;
                Ok(InviteDone {
                    email: created.email,
                    role: created.role,
                    expires_at: created.expires_at,
                    link: created.link,
                    code: created.code,
                    email_sent: created.email_sent,
                    email_error: created.email_error,
                })
            })();
            let _ = tx.send(result.map_err(|error| format!("{error:#}")));
        });

        self.pending = Some(rx);
        self.stage = Stage::Working;
        self.note = None;
    }

    fn done_lines(&self) -> Vec<Line<'static>> {
        let Some(done) = &self.done else {
            return Vec::new();
        };
        let t = tokens();
        let mut lines = vec![
            Line::from(vec![
                Span::styled("invited  ", Style::default().fg(t.muted)),
                Span::styled(done.email.clone(), Style::default().fg(t.text)),
            ]),
            Line::from(vec![
                Span::styled("role     ", Style::default().fg(t.muted)),
                Span::styled(done.role.clone(), Style::default().fg(t.text)),
            ]),
            Line::from(vec![
                Span::styled("expires  ", Style::default().fg(t.muted)),
                Span::styled(done.expires_at.clone(), Style::default().fg(t.text)),
            ]),
        ];

        // Delivery is reported, never assumed: "sent" when it was not is the one
        // failure that leaves someone waiting for a mail that never comes.
        lines.push(Line::from(Span::styled(
            if done.email_sent {
                "the invite email was sent".to_string()
            } else {
                match done.email_error.as_deref() {
                    Some(reason) => format!("the invite email was NOT sent: {reason}"),
                    None => "the invite email was NOT sent".to_string(),
                }
            },
            delivery_style(done.email_sent, t),
        )));

        lines
    }

    /// The link and the code, which are the credentials here.
    fn secret_lines(&self) -> Vec<Line<'static>> {
        let Some(done) = &self.done else {
            return Vec::new();
        };
        let t = tokens();
        let mut lines = Vec::new();
        match &done.link {
            Some(link) => lines.push(Line::from(Span::styled(
                link.clone(),
                Style::default().fg(t.text),
            ))),
            // A deployment with no public URL cannot build a join link. Saying so
            // in words points at the code, which still works.
            None => lines.push(Line::from(Span::styled(
                "no link — this deployment has no public URL; give them the code",
                Style::default().fg(t.warning),
            ))),
        }
        lines.push(Line::from(vec![
            Span::styled("code  ", Style::default().fg(t.muted)),
            Span::styled(
                done.code.clone(),
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            ),
        ]));
        lines
    }

    fn outcome_note(&self) -> String {
        "Shown once: only hashes are stored. This screen is not written to the transcript; esc \
         closes it and the link and code are gone."
            .to_string()
    }

    fn apply_pending(&mut self, app: &mut App) {
        let Some(rx) = &self.pending else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(done)) => {
                app.push(
                    EntryRole::Info,
                    format!(
                        "invited {} as {} — the link and code are in the overlay only",
                        done.email, done.role
                    ),
                );
                self.done = Some(done);
                self.pending = None;
                self.stage = Stage::Done;
            }
            Ok(Err(message)) => {
                self.note = Some(message);
                self.pending = None;
                self.stage = Stage::Form;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.note = Some("the invite stopped without an answer".to_string());
                self.pending = None;
                self.stage = Stage::Form;
            }
        }
    }
}
/// Where the caret goes: inside the value of the focused field, not on the prompt
/// behind the overlay.
fn caret_for(fields: Rect, form: &Form) -> Option<Position> {
    let y = fields.y + form.focus as u16;
    if y >= fields.y + fields.height {
        return None;
    }
    // `fields` is already inside the popup's border: label, then the two spaces
    // the line puts between the label and the value.
    let lead = form.label_width() as u16 + 2;
    let typed = form.value(form.focus).chars().count() as u16;
    let x = (fields.x + lead + typed).min(fields.x + fields.width.saturating_sub(1));
    Some(Position::new(x, y))
}
