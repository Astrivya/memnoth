impl Session {
    /// A new session. Its id keeps the creation millisecond as a sortable,
    /// filename-safe prefix and adds 128 bits of operating-system randomness,
    /// so ids created in the same millisecond are distinct and unguessable.
    pub fn new(model: impl Into<String>) -> Self {
        let created_ms = now_ms();
        Self {
            id: new_session_id(created_ms),
            model: model.into(),
            created_ms,
            messages: Vec::new(),
            receipts: Vec::new(),
            writes: Vec::new(),
            checkpoints: Vec::new(),
            approvals: Vec::new(),
            subagents: Vec::new(),
            compaction_losses: Vec::new(),
            input_tokens: 0,
            output_tokens: 0,
            project_id: None,
            incognito: false,
        }
    }

    /// A new incognito session: identical to [`Session::new`] except that
    /// [`Session::is_incognito`] is `true` and [`Session::save`] refuses to
    /// persist it. The session lives only in memory; losing the process
    /// loses it, by design.
    pub fn new_incognito(model: impl Into<String>) -> Self {
        Self::new(model).with_incognito(true)
    }

    /// Set the incognito flag on a session being built, builder-style, so a
    /// constructor that cannot take the flag (such as [`Session::from_rows`])
    /// can still produce an incognito session:
    /// `Session::from_rows(...).with_incognito(true)`.
    pub fn with_incognito(mut self, incognito: bool) -> Self {
        self.incognito = incognito;
        self
    }

    /// Whether this session is incognito: kept only in memory, and refused
    /// by [`Session::save`] rather than written to disk.
    pub fn is_incognito(&self) -> bool {
        self.incognito
    }

    /// Record one completed file edit.
    pub fn record_write(&mut self, write: WriteReceipt) {
        self.writes.push(write);
    }

    /// Record one approval decision.
    pub fn record_approval(&mut self, approval: ApprovalRecord) {
        self.approvals.push(approval);
    }

    /// Append one compaction loss record, carried verbatim.
    ///
    /// The payload must already carry its chain fields (`seq_in_session`,
    /// `prev_hash`, and the `record_id` hashed over them): stamping is the
    /// compacting writer's job, because only it can recompute the id. This
    /// crate appends the row as given, so what was stamped is what a reload
    /// reads back.
    pub fn append_loss_record(&mut self, row: CompactionLossRow) {
        self.compaction_losses.push(row);
    }

    /// Every compaction loss record this session carries, in append order.
    ///
    /// Termination is the caller's to interpret: this returns the rows, each
    /// payload still owned by whichever crate compacted.
    pub fn compaction_losses(&self) -> &[CompactionLossRow] {
        &self.compaction_losses
    }

    /// Decisions recorded for one turn.
    pub fn approvals_for_turn(&self, turn_id: usize) -> Vec<&ApprovalRecord> {
        self.approvals
            .iter()
            .filter(|approval| approval.turn_id == Some(turn_id))
            .collect()
    }

    /// Record one turn's receipt.
    pub fn record_receipt(&mut self, receipt: TurnReceipt) {
        self.receipts.push(receipt);
    }

    /// The most recent receipt, which is what `/context` shows.
    pub fn last_receipt(&self) -> Option<&TurnReceipt> {
        self.receipts.last()
    }

    /// The prompt bytes one recorded turn sent, by turn order (0-based).
    ///
    /// A receipt written before `prompt` existed — or one whose turn failed
    /// before a prompt was assembled — has no bytes to reproduce, and that is
    /// `None` rather than an empty string: "nothing was sent" and "an empty
    /// prompt was sent" are different answers.
    pub fn replay_prompt(&self, turn: usize) -> Option<&str> {
        self.receipts
            .get(turn)
            .map(|receipt| receipt.prompt.as_str())
            .filter(|prompt| !prompt.is_empty())
    }

    /// Every turn that recorded prompt bytes, oldest first, with its index.
    ///
    /// The index is the receipt's own position, so a caller can pair a replayed
    /// prompt with the turn number the writes and approvals were stamped with.
    pub fn prompts(&self) -> impl Iterator<Item = (usize, &TurnReceipt, &str)> {
        self.receipts
            .iter()
            .enumerate()
            .filter(|(_, receipt)| !receipt.prompt.is_empty())
            .map(|(index, receipt)| (index, receipt, receipt.prompt.as_str()))
    }

    /// Total known spend, and how many turns it covers. A turn with no price is excluded rather
    /// than counted as free, so `(micros, priced_turns)` cannot silently understate a bill.
    pub fn spend(&self) -> (u64, usize) {
        let mut total = 0;
        let mut priced = 0;
        for receipt in &self.receipts {
            if let Some(micros) = receipt.cost_micros {
                total += micros;
                priced += 1;
            }
        }
        (total, priced)
    }

    /// Append a message. Returns `()` on purpose: an earlier version returned
    /// `&Message` and reached for it with `expect("just pushed")`, which is a
    /// panic path in a recorder whose entire job is to not lose the transcript.
    /// No caller wanted the reference.
    pub fn push(&mut self, role: Role, content: impl Into<String>) {
        self.messages.push(Message::new(role, content));
    }

    pub fn user(&mut self, content: impl Into<String>) {
        self.push(Role::User, content);
    }

    pub fn assistant(&mut self, content: impl Into<String>) {
        self.push(Role::Assistant, content);
    }

    /// Record provider accounting for one turn.
    pub fn account(&mut self, input: u64, output: u64) {
        self.input_tokens += input;
        self.output_tokens += output;
    }

    /// Build a session from `(role, text)` rows, for persistence.
    ///
    /// Two vocabularies exist because they answer different questions: [`Message`] is what is
    /// written to disk (one row per line, tolerant of a truncated tail), the wire's chat message
    /// is what the provider sees (tool ids and call lists included). This crate deliberately
    /// knows only the first; the adapter in `memnoth-runtime` owns the conversion, so the format
    /// does not depend on any one provider's wire shape.
    pub fn from_rows<I>(id: impl Into<String>, model: impl Into<String>, rows: I) -> Self
    where
        I: IntoIterator<Item = (Role, String)>,
    {
        let created_ms = now_ms();
        Self {
            id: id.into(),
            model: model.into(),
            created_ms,
            messages: rows
                .into_iter()
                .map(|(role, content)| Message {
                    role,
                    content,
                    at_ms: created_ms,
                })
                .collect(),
            receipts: Vec::new(),
            writes: Vec::new(),
            checkpoints: Vec::new(),
            approvals: Vec::new(),
            subagents: Vec::new(),
            compaction_losses: Vec::new(),
            input_tokens: 0,
            output_tokens: 0,
            project_id: None,
            incognito: false,
        }
    }

    /// The conversation as `(role, text)` rows, tool rows dropped.
    ///
    /// A file written before the "no tool rows" rule existed can still contain them, and a
    /// resumed session must not put an orphan `tool_result` in front of the model — so they are
    /// filtered on the way out as well as on the way in.
    pub fn rows(&self) -> impl Iterator<Item = (Role, &str)> {
        self.messages
            .iter()
            .filter(|message| message.role != Role::Tool)
            .map(|message| (message.role, message.content.as_str()))
    }

    /// Give each turn the instant it was actually asked.
    ///
    /// [`Session::from_chat`] cannot know when a turn happened — a `ChatMessage` carries no
    /// timestamp — so every row it builds is stamped with the moment of the save. A caller that
    /// *does* know (the UI records the instant at submit) hands the values over here, which is
    /// what lets a rewind anchor a fork to a real point in the vault's history instead of to
    /// "whenever the file was written".
    ///
    /// Missing entries are left alone and extra ones ignored: a resumed session has fewer
    /// known times than the branch it came from, and neither case is an error.
    pub fn stamp_turns(&mut self, at_ms: &[i64]) {
        let mut times = at_ms.iter();
        for message in self.messages.iter_mut() {
            if message.role != Role::User {
                continue;
            }
            match times.next() {
                Some(at) => message.at_ms = *at,
                None => break,
            }
        }
    }

    /// Indices of the messages that started a turn. What `/rewind` lists.
    pub fn turns(&self) -> Vec<usize> {
        self.messages
            .iter()
            .enumerate()
            .filter(|(_, message)| message.role == Role::User)
            .map(|(index, _)| index)
            .collect()
    }

    /// Cut the conversation back to just before turn `turn` (0-based), keeping the user's
    /// prompt at that index. Returns whether anything was cut.
    ///
    /// Rewinding to a turn and keeping the prompt is the useful shape: you re-ask the question
    /// differently, you do not delete it and retype it.
    pub fn rewind_to_turn(&mut self, turn: usize) -> bool {
        let Some(start) = self.turns().get(turn).copied() else {
            return false;
        };
        if start + 1 >= self.messages.len() {
            return false;
        }
        self.messages.truncate(start + 1);
        // The ledger follows the conversation: a fork keeps only the turns it keeps, or its
        // spend would bill answers that are no longer in it.
        self.receipts.truncate(turn);
        // Truncate writes and checkpoints that occurred after the rewind point.
        // We keep writes from turns <= turn, and remove writes from turns > turn.
        let write_cutoff = self
            .writes
            .iter()
            .position(|w| w.turn_id.is_some_and(|id| id > turn))
            .unwrap_or(self.writes.len());
        self.writes.truncate(write_cutoff);
        // Checkpoints are one per turn boundary, so we keep checkpoints for turns < turn
        self.checkpoints.retain(|cp| cp.turn_id < turn);
        true
    }

    /// Cut the conversation back to just before turn `turn` (0-based), dropping that turn's
    /// prompt too. Returns whether anything was cut.
    ///
    /// This is the shape an edited message needs: the edited text is sent as a new turn in
    /// the old one's place, so keeping the old prompt would leave the model reading both.
    /// The ledger follows the messages, like [`Session::rewind_to_turn`]: receipts, writes,
    /// approvals and checkpoints stamped at `turn` or later go with the turns they describe.
    /// Callers that must keep the original should [`Session::fork`] and save it first.
    pub fn cut_before_turn(&mut self, turn: usize) -> bool {
        let Some(start) = self.turns().get(turn).copied() else {
            return false;
        };
        self.messages.truncate(start);
        self.receipts.truncate(turn);
        let write_cutoff = self
            .writes
            .iter()
            .position(|w| w.turn_id.is_some_and(|id| id >= turn))
            .unwrap_or(self.writes.len());
        self.writes.truncate(write_cutoff);
        let approval_cutoff = self
            .approvals
            .iter()
            .position(|a| a.turn_id.is_some_and(|id| id >= turn))
            .unwrap_or(self.approvals.len());
        self.approvals.truncate(approval_cutoff);
        self.checkpoints.retain(|cp| cp.turn_id < turn);
        true
    }

    /// Add a checkpoint at the current turn boundary.
    pub fn add_checkpoint(&mut self, turn_id: usize, label: String) {
        self.checkpoints.push(Checkpoint {
            at_ms: now_ms(),
            turn_id,
            label,
        });
    }

    /// A copy under a new id, so a rewind can branch instead of destroying the original.
    pub fn fork(&self, tag: &str) -> Self {
        Self {
            id: format!("{}-fork-{tag}", self.id),
            created_ms: now_ms(),
            ..self.clone()
        }
    }

    /// Where this session lives under a workspace.
    pub fn path(&self, sessions_dir: &Path) -> PathBuf {
        sessions_dir.join(format!("{}.jsonl", self.id))
    }

    /// The complete canonical JSONL representation of this session.
    ///
    /// One header line followed by every body row, each newline-terminated.
    /// Exposed so a store can compare versions and append only newly added
    /// rows without re-serialising the public row types itself.
    pub fn to_jsonl(&self) -> Result<String> {
        let mut out = String::new();
        out.push_str(&serde_json::to_string(&Header {
            // Each row kind past messages bumped the version (see
            // `FORMAT_VERSION`): `load` classifies each line by shape, so an
            // older file keeps loading — and a *newer* one is refused by
            // version instead of being mistaken for a corrupt one.
            version: FORMAT_VERSION,
            id: self.id.clone(),
            model: self.model.clone(),
            created_ms: self.created_ms,
            project_id: self.project_id.clone(),
            incognito: self.incognito,
        })?);
        out.push('\n');
        for message in &self.messages {
            out.push_str(&serde_json::to_string(message)?);
            out.push('\n');
        }
        for receipt in &self.receipts {
            out.push_str(&serde_json::to_string(receipt)?);
            out.push('\n');
        }
        for write in &self.writes {
            out.push_str(&serde_json::to_string(write)?);
            out.push('\n');
        }
        for checkpoint in &self.checkpoints {
            out.push_str(&serde_json::to_string(checkpoint)?);
            out.push('\n');
        }
        for approval in &self.approvals {
            out.push_str(&serde_json::to_string(approval)?);
            out.push('\n');
        }
        for subagent in &self.subagents {
            out.push_str(&serde_json::to_string(subagent)?);
            out.push('\n');
        }
        for loss in &self.compaction_losses {
            out.push_str(&serde_json::to_string(loss)?);
            out.push('\n');
        }
        Ok(out)
    }

    /// Body rows appended since `previous`, when `previous` is an exact prefix
    /// of every section and the header is unchanged.
    ///
    /// `None` means the change was not append-only (a rewind, a compaction, a
    /// renamed header), so the caller must rewrite the whole file. An empty
    /// string means nothing changed.
    pub fn append_delta(&self, previous: &Session) -> Result<Option<String>> {
        let same_header = self.id == previous.id
            && self.model == previous.model
            && self.created_ms == previous.created_ms
            && self.project_id == previous.project_id
            && self.incognito == previous.incognito;
        if !same_header {
            return Ok(None);
        }
        let mut out = String::new();
        if !append_new_rows(&self.messages, &previous.messages, &mut out)?
            || !append_new_rows(&self.receipts, &previous.receipts, &mut out)?
            || !append_new_rows(&self.writes, &previous.writes, &mut out)?
            || !append_new_rows(&self.checkpoints, &previous.checkpoints, &mut out)?
            || !append_new_rows(&self.approvals, &previous.approvals, &mut out)?
            || !append_new_rows(&self.subagents, &previous.subagents, &mut out)?
            || !append_new_rows(
                &self.compaction_losses,
                &previous.compaction_losses,
                &mut out,
            )?
        {
            return Ok(None);
        }
        Ok(Some(out))
    }

    /// Write the session, creating the directory if needed. Returns the path written.
    ///
    /// An incognito session ([`Session::is_incognito`]) is refused with an
    /// error before anything touches the filesystem — no directory is
    /// created and no file is written — so a caller that forgets to check
    /// cannot persist one by accident. The refusal is an error rather than
    /// a silent no-op so the caller notices: silently "succeeding" at not
    /// saving is how a session the user expected to resume vanishes.
    pub fn save(&self, sessions_dir: &Path) -> Result<PathBuf> {
        if self.incognito {
            anyhow::bail!(
                "incognito session {} is not saved: incognito sessions stay in memory and are never written to disk",
                self.id
            );
        }
        fs::create_dir_all(sessions_dir)
            .with_context(|| format!("cannot create {}", sessions_dir.display()))?;
        let path = self.path(sessions_dir);
        let out = self.to_jsonl()?;
        // Write-then-rename: a crash mid-save leaves the previous session intact rather
        // than a half-written file that reads as a short conversation.
        let tmp = path.with_extension("jsonl.tmp");
        {
            let mut file = fs::File::create(&tmp)
                .with_context(|| format!("cannot write {}", tmp.display()))?;
            file.write_all(out.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp, &path)?;
        Ok(path)
    }

    /// Read a session back. A file whose header line is missing is an error, not an empty
    /// session: silently returning nothing is how a corrupted log looks like a new one.
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        let mut lines = text.lines().filter(|l| !l.trim().is_empty());
        let header: Header = serde_json::from_str(lines.next().context("session file is empty")?)
            .context("session header is not valid JSON")?;
        // A file this build cannot know the shape of is refused here, before any line is parsed:
        // "upgrade memnoth" is actionable, "malformed message line" is not.
        if header.version > FORMAT_VERSION {
            anyhow::bail!(
                "{} was written by a newer memnoth (format {}); this build reads up to {}",
                path.display(),
                header.version,
                FORMAT_VERSION
            );
        }
        let mut rows = BodyRows::default();
        for line in lines {
            rows.push(parse_body_line(line, path)?);
        }
        Ok(rows.into_session(header))
    }

    /// Read a session back, keeping the complete prefix when a body line is
    /// damaged.
    ///
    /// Lines are parsed in order and the first line that cannot be parsed —
    /// torn JSON, or well-formed JSON of the wrong shape — stops the load:
    /// the session built from every complete line before it is returned with
    /// a [`LoadReport`] naming the damage, instead of losing the whole file
    /// to one bad line. Lines after the first bad one are dropped even when
    /// they would parse, because what is missing between them and the good
    /// prefix cannot be known.
    ///
    /// Tolerance covers body lines only. An unreadable file, an empty one,
    /// an invalid header, and a header written by a newer format still fail
    /// exactly as in [`Session::load`]: without a trustworthy header there
    /// is no session identity to recover into. Blank lines are ignored, as
    /// in `load`.
    ///
    /// Saving the returned session rewrites the file without the dropped
    /// tail, so a caller that saves should surface the report first. That is
    /// why there is deliberately no tolerant variant that discards the
    /// report: the caller decides what the loss means before it becomes
    /// permanent.
    pub fn load_tolerant(path: &Path) -> Result<(Self, LoadReport)> {
        let text =
            fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        let lines: Vec<&str> = text.lines().collect();
        let mut index = 0;
        while index < lines.len() && lines[index].trim().is_empty() {
            index += 1;
        }
        let Some(header_line) = lines.get(index) else {
            anyhow::bail!("session file is empty");
        };
        let header: Header =
            serde_json::from_str(header_line).context("session header is not valid JSON")?;
        if header.version > FORMAT_VERSION {
            anyhow::bail!(
                "{} was written by a newer memnoth (format {}); this build reads up to {}",
                path.display(),
                header.version,
                FORMAT_VERSION
            );
        }
        index += 1;

        let mut rows = BodyRows::default();
        let mut first_error_line = None;
        let mut dropped_tail_lines = 0;
        while index < lines.len() {
            let line = lines[index];
            if line.trim().is_empty() {
                index += 1;
                continue;
            }
            match parse_body_line(line, path) {
                Ok(row) => {
                    rows.push(row);
                    index += 1;
                }
                Err(_) => {
                    first_error_line = Some(index + 1);
                    dropped_tail_lines = lines[index..]
                        .iter()
                        .filter(|damaged| !damaged.trim().is_empty())
                        .count();
                    break;
                }
            }
        }

        let session = rows.into_session(header);
        let report = LoadReport {
            recovered_turns: session.turns().len(),
            dropped_tail_lines,
            first_error_line,
        };
        Ok((session, report))
    }
}

/// Serialize only the suffix of `current` beyond `prior`, or return `false`
/// when `prior` is not an exact prefix (a rewrite is required).
fn append_new_rows<T: PartialEq + serde::Serialize>(
    current: &[T],
    prior: &[T],
    out: &mut String,
) -> Result<bool> {
    if prior.len() > current.len() || current[..prior.len()] != *prior {
        return Ok(false);
    }
    for row in &current[prior.len()..] {
        out.push_str(&serde_json::to_string(row)?);
        out.push('\n');
    }
    Ok(true)
}
