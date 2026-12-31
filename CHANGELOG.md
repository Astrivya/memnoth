# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Fixed

- Delete a conversation’s checkpoints with the conversation so reusing its name starts with an empty history.
- **An MCP server that fails to start now says why.** `mn mcp call`, `mn mcp test` and the agent showed only `Broken pipe` or `closed its stdout`. The error now ends with the server's last stderr lines, with the credentials it was given masked.
- **`/kg viz` opens an offline 3D code-graph explorer.** Drag to orbit, scroll to zoom, toggle resolved calls only, export PNG, and inspect links by kind; no third-party JS or CDN requests. (#345)
- **Vault persistence has an end-to-end acceptance test** covering SQLite rows and every CLI read surface. (#346)
- **`/undo` twice stays on the original session.** Derived `-rewind` snapshots are no longer mistaken for the live conversation. (#353)
- **`/brief` counts every qualifying session.** The 50-file scan limit no longer truncates the weekly session count. (#355)
- **`/vault` write commands refuse bad options instead of changing memory.** Invalid `--keep`, `--apply=false`, unknown flags and unquoted multi-word names now return a usage error. (#356)
- **`/config set provider.model` survives the next theme change**, and `/connect` selects keyless local providers without asking for an API key. (#357)
- **The command dropdown no longer offers rows that only print usage**, and bare `/vault` and `/audit` rows open their screens ahead of their subcommands. (#358)
- **`/inbox` describes its pasted-JSON input honestly**, and `/kg impact` uses the same default depth as `mn impact`. (#359)
- Preserve saved sessions during checkpoint restore.
- Carry checkpoint history across session renames.
- Skip occupied checkpoint slots when metadata is damaged.
- **CLI graph records resolved call edges and MCP KG tools use them.** `mkg index` resolves declaration-scoped calls into a `calls` table; `kg_impact`, `kg_why`, `kg_communities` and `kg_risk` answer from them when present, and still fall back on mention-only graphs. `kg_services` parses compose services and routes, and `kg_semdiff` bridges to `memnoth kg semdiff` when the CLI binary is present. (#160, #156)
- **`run_command` preserves inline Windows quoting, reports timeouts with partial output, and records test results for goal evaluation.** (#136)
- **Design brief + plan + goal workflow.** `plan generate --brief` stores the brief as design beliefs and derives plan steps, `plan verify` checks plan steps against workspace/vault/graph state and runs after write turns, design tokens from CSS/Tailwind/brief are indexed for `kg index` (`--brief` captures the brief), design beliefs are injected into model context, goals evaluate after turns against real state, and plans/goals share a project scope across sessions. (#190, #191, #192, #194, #195, #196, #197)
- **`mn agents run <task>` runs a headless worker and records it on the coordination board** so `agents list` / `agents result` show its status and output. (#153)
- **Call-receipt rotation now happens on disk.** `append_call` rotates over the line cap (`MEMNOTH_MCP_CALL_RECEIPT_MAX_LINES`, default 10,000) into numbered archive files while keeping the genesis anchor and tail verifiable, and `verify_path` accepts the rotated shape. (#155)
- **`mn ask` saves resolved answers in the vault as decision beliefs.** The question names the entity and the answer carries provenance; `--no-store` keeps a strictly read-only query. (#198)
- **API key prompt title matches the selected model's provider.** Tests guard the form display and routing for OpenRouter and other non-Anthropic providers. (#179)
- **Palette regression guard keeps not-wired handlers out of offered commands, and `/memory` is covered as a real vault-status screen.** (#163)
- **`mcp add` edits Codex `config.toml` without deleting comments or formatting.** Codex updates now use `toml_edit` and preserve BOM/CRLF and unrelated tables, matching the remove path. (#213)
- **MCP call receipts serialize appends across processes and recover from a torn final line.** An OS file lock beside the log guards read-tail-then-append, appends sync to disk, a crash-torn last line is logged and truncated before the next append, and `verify_path` reports it as `torn_tail` while still verifying the valid prefix. (#202, #204)
- **Cloud sync --watch no longer reuploads unchanged sessions and `--dry-run` sends no heartbeat.** Watch keeps a per-session fingerprint so a session uploads once until its report changes. (#243, #247)
- **One unreadable session file no longer blocks cloud sync for healthy sessions.** Damaged files are skipped with a warning naming the path, and the remaining sessions upload. (#199)
- **`session start` refuses to overwrite an existing session, `--resume` requires the named session, and `--model` on resume updates the header.** Missing resume targets leave the session directory unchanged. (#242, #244, #245)
- **`completion show`, `install` and `uninstall` reject an unknown `--shell` with a usage error** naming the supported shells instead of falling back to bash or auto-detection. (#248)
- **TUI sidebar and brief vault counts refresh after local vault changes.** The cache key includes the SQLite `-wal`/`-shm` sidecars, so writes that have not checkpointed still update entities and facts. (#186)
- **`/sync pause`, `status`, `doctor`, `conflicts` and `resolve` run the command that was typed.** They all started a session sync. `/sync now` and `/sync restore` point at a terminal, because they can replace the vault a session is using.
- **Changing the theme or mode no longer undoes `/privacy`, `/telemetry` or `/projects use`.** The session saved an old copy of its settings over theirs.
- **TUI `/sessions` rename shows a clear editable field with the current name and a cursor.** Typing edits the visible field instead of seeming to do nothing. (#189)
- **KG LSP framing distinguishes incomplete frames from malformed headers.** `decode_frame` returns `Complete`, `NeedMore` or `Malformed(reason)`; clients drop bad frames instead of waiting forever and the in-process server returns an error. (#159)
- **Shared tasks can be completed or released, dependencies block claims, and leaving frees unfinished work.** `coord_task_complete` and `coord_task_release` require the claiming session, `depends_on` must name an existing task and blocks claiming until done, and `coord_leave` returns unfinished claimed tasks to pending. (#222)
- **MCP instructions, the agent guide, and tool descriptions only name tools the active profile can call.** Profiles now get instructions filtered to their advertised surface (plus `kg_more` reachables), and descriptions no longer point at profile-specific tools. (#223)
- **Corrections show the new text in MCP search/as-of results and fact search.** `vault correct` and `mem_supersede` record the corrected summary as a new fact, and `mem_search`/`vault_asof` include entity summaries so the corrected statement is visible. (#209)
- **`why` and `/evidence` show every current vault fact with its source.** `vault asof` carries provenance-aware facts and both screens read its top-level `facts` list instead of looking for facts nested inside entities. (#216)
- **Setup web accepts requests whose body arrives after the headers, including on Windows.** Accepted sockets now switch back to blocking mode, and failed POSTs show an error in the page. (#226)
- **Setup web no longer resets host checkboxes every 1.5 seconds.** Polling updates only the event log, preserving user selection and checkbox focus, and client-side error/verdict lines survive refreshes. Clear selection explicitly re-renders the list. (#211)
- **Setup reports `partial` with failed client names/details when only some selected hosts succeed.** `registered` now requires every selected host to be proved; the event log and terminal summary surface the failing host. (#228)
- **TUI model-free search falls back to individual meaningful words.** Questions like "which database do we use" and "where is beta defined" now find vault facts and graph symbols, and built graphs no longer get told to run `kg index`. (#217)
- **`vault remember` creates new entries with their summary directly**, removing the zero-length supersede version that made every new entry show up as a contradiction and appear twice in history. (#215)
- **`coord_task_claim` is atomic across sessions.** The claim is one conditional UPDATE, so concurrent callers get exactly one winner and the rest are told who holds the task. (#214)
- **`mn serve` returns JSON 400 for invalid requests instead of plain text or 500.** Missing/invalid query fields and bad path parameters are converted to the `{ok:false,error}` JSON envelope, and empty queries/invalid dates map to 400 while real faults stay 500. (#236)
- **MCP `evidence_receipt_verify` resolves the served workspace and full commit id.** It now reads `.memnoth/receipts/<full-sha>.json` from the project root for `HEAD`, short IDs and full commit IDs. (#224)
- **`/checkpoint` + `/undo` now restores the newest checkpoint first, and `/redo` moves forward again.** Cursor semantics changed so the first undo after a checkpoint restores that checkpoint; messages also say only the commit id is recorded and that files are not snapshotted/restored. (#220)
- **Read-only MCP registrations keep `kg_index` usable.** It is removed from the host deny list and allowed through `mcp test --tool`/expected-denial probes, matching the server's read-only exemption. (#227)
- **TUI `/status` reports the open chat instead of always `main`.** It passes the current session name to `session status` and shows an empty in-memory summary before a new chat is saved. (#233)
- **Setup console closing summary remembers clients written during the session.** Later dry runs or Clear selection no longer overwrite the result with `not configured`/`no changes`; the summary names the written clients. (#230)
- **`mn setup --yes` no longer reports MCP as ready without starting or registering it.** It prints the same "available but not started" note as a declined prompt and drops the misleading "starting MCP server" line. (#229)
- **`/setup` no longer freezes the session.** Setup waits for typed answers, which a session cannot give it, so the command now says to run `memnoth setup` in a terminal.
- **TUI `/vault history` shows each version's real end time and formats timestamps as dates.** Closed versions no longer look current and raw millisecond values are no longer printed. (#238)
- **`/teams lock` and `/teams audit` use the documented defaults in a session.** A lock lasts 30 minutes, not 60, and the audit covers 24 hours, not 7 days.
- **Help and the command dropdown describe their rows correctly.** `/help` names the screens that Ctrl+1 to Ctrl+8 open, `/screen-reader plain` replaces a row that turned plain output off, and `/models` is no longer listed twice.
- **`vault history` labels facts as `fact:` and shows the recorded `source:` separately; unknown sources say `unknown`.** (#239)
- **TUI `/vault` commands keep names with spaces together.** Quoted names and `/vault remember Name With Spaces -- fact` now save under the full name, and history/forget/asof accept quoted names too. (#208)
- **TUI `/diff` loads the workspace's uncommitted Git changes.** Opening it no longer always shows an empty viewer; with nothing to review the header says so plainly. (#221)
- **MCP `git_diff` includes staged and unstaged changes by default.** It compares against `HEAD` (falling back to the index on an unborn branch), while `staged: true` still shows staged changes only. (#210)
- **Failed `mn mcp restart` now exits non-zero and explains the state.** The error suggests `--force`; a successful stop says stdio hosts relaunch themselves while an HTTP server must be started again. (#235)
- **`mn mcp serve` and `mn mcp add --local` use the saved profile.** An explicit `--profile` still wins, and `mcp profile set` now notes that existing client registrations keep their old profile until re-added. (#232)
- **Generated `.memnoth/graph.db` files stay out of Git.** First use inside a Git worktree writes a self-ignoring `.memnoth/.gitignore` for graph state without changing tracked files; non-Git folders are untouched. (#240)
- **Vault and MCP refuse empty entity names and facts.** `vault remember` and MCP `mem_add_fact` reject blank or space-only values instead of storing them under a nameless entry. (#218)
- **MCP `next_step` calls remain valid JSON for Hindi and other non-ASCII names.** Search/explore/history suggestions now serialize names as JSON string literals instead of Rust debug escapes. (#225)
- **`mem_ingest` on a single file keeps its own name and errors on missing paths.** Direct file ingests no longer collapse to `file:` and overwrite each other; unreadable files are reported as `files_skipped`. (#207)
- **MCP activity journal rotation is serialized across processes.** The size check, rotation and append run under an OS file lock, and failed journal writes are logged instead of silently dropped. (#205)
- **`mn` no longer waits on an impossible harness connection at startup.** The optional harness handshake runs only when `MEMNOTH_API_SOCKET` names a driver socket, instead of probing the per-process path and paying Windows' two-second TCP timeout for every command. (#237)
- **TUI slash commands run on the first Enter.** Typing a complete two-word command such as `/kg index` or `/vault status` no longer rewrites it to its family (`/kg `); all two-word palette rows are covered by a regression test. (#219)
- **`/permissions` and the `/connect` info box no longer stop the program in a small window.** They shrink to fit instead.
- **`mn config get vault` reports the same path as `mn vault status`.** The effective default now comes from the already-resolved context path, so it respects `MEMNOTH_HOME`, the namespace and a project-local vault instead of printing `~/vault.db`. (#234)
- **`mn mcp doctor` reports the advertised tool count for every profile.** The `profile:` line now uses the same KG-collapse and web-opt-out projection as the published table and server, so `code` and `full` no longer look short of tools. (#231)
- **MCP fact search hides forgotten entities and counts corrected facts once.** `search_observations` now requires the owning entity to be current at the requested instant, so `mem_find_facts`/`search_all` stop returning forgotten facts while `as_of` can still reconstruct them; superseded revisions no longer duplicate a copied fact. (#212)
- The install script no longer prints `No such file or directory` while it waits for the first bytes of a download. (#177)
- Exiting the TUI restores the shell screen even when a terminal mode is unsupported and prints a resume command for the saved session.
- **HTTP MCP requests report deadlines instead of closing silently.** An SSE request that reaches its deadline cancels its work and emits one terminal JSON-RPC error (`-31000`, `data.deadlineMs`); a plain JSON request past its deadline returns HTTP 504 with the same error body. Writes are clamped to the remaining budget, cancellation reasons are logged distinctly, and `HttpTiming` exposes `write_budget` (30 s) and `request_budget` (600 s). Deadline tests use an injectable per-server clock so host load cannot fail healthy requests.
- **Compaction pins persist in the vault across sessions.** Pinning an entry in a compaction-loss record writes a `fact` observation keyed by the entry's content hash. Context selection honours a live pin in later sessions by keeping the matching fact verbatim. Unpinning revokes the pin entity, and an expiry deadline stops the pin from being honoured at or after that instant.
- The `/help` Global tab now labels the `/` key action as `commands` instead of `discover`, so it no longer reads like a `/discover` command exists. (#267)
- **Expiry staging rejects instants outside a closed live validity window.** The old overlap check was redundant with `invalid_at > valid_from`; it now checks `valid_to` too. (#270)
- The open `/mcps` Hosts view refreshes after the companion applies an agent change from the web console.
- The MCP client enforces `idle_timeout` (5 minutes by default). The next request after that long without a reply checks the server with a `ping` first, and reconnects if it no longer answers. A server that answers keeps its connection and state. (#154)
- **Memnoth answers requests that an MCP server sends it.** A server that pinged Memnoth or asked for its roots during a call got no answer, so the call hung until it timed out. If the request happened to use the call's id, it was even read as the call's result. `ping` is now answered and the rest are refused, over stdio and HTTP. HTTP event streams are read as they arrive.

### Added

- **Delegated subagents can use `isolation: worktree`.** A child that asks for a worktree runs its file, search, shell and graph tools in a per-child git worktree created from `HEAD`, while the main checkout stays untouched. The worktree is removed on success, failure and cancellation; any changes are returned as a diff in the delegate result before cleanup.
- **`memnoth vault affected <name>` finds work done under an old belief.** For each superseded version it lists the commits on the current branch and the chats that mention the belief while that version was current. `--term` adds other words to search for. A mention is a lead to review, not proof that the work relied on the belief. Read-only.
- **`memnoth vault init --local` keeps a workspace's vault in `<workspace>/.memnoth`.** The choice is recorded by `.memnoth/local-vault`, excluded from git by `.memnoth/.gitignore`, and shown in `mn vault status` and `mn doctor`; deleting the marker returns to the per-user `~/.memnoth/vault.db` without moving either database. Existing vaults are not migrated automatically.
- **Tool-call reliability for common model mistakes.** `/delegate` resolves role aliases and close spellings (`explorer`, `scout`, `reviewer`, `tester`, separator/case variants, unique truncated names), `delegate` accepts `agent`/`prompt` input aliases, `read_file` lists a directory instead of failing when pointed at a folder, and `search_text`/`read_file` accept common argument aliases and numeric-string bounds.
- **Polished, scrollable subagent Focus view and Agent Deck inspector.** Focus renders a structured activity card with event glyphs, tone-coloured errors/results, wrapped rows, exact visual-line scrolling (arrows, PgUp/PgDn, Home/End, mouse wheel), a cleaner composer, and scroll position; the Deck inspector is wider, scrollable with Ctrl+arrows/PgUp/PgDn/Home/End and wheel, and shows its position when overflowed.
- **Managed runs for applications (`start_run` / `run_control`) and a linked Work deck.** Long-running services start directly in a verified workspace `cwd` with the scrubbed environment, register in the same job registry the Work deck shows, and return a `run_id`, pid, status, optional `ready_port` check and startup log. Detached shell idioms (`start`, `nohup`, trailing `&`) are refused with guidance to use `start_run`. `run_control` validates `status`/`logs`/`wait`/`stop` and observes cancellation. Work deck tab counts no longer include the two action rows, and run rows show the actual command. Jobs kill their whole process tree on cancel/exit and never join reader threads on the UI thread.
- **Path and root diagnostics.** `mn doctor` / `mn vault status` show the physical path behind symlinked or junctioned state, detect shadowing `mn`/`memnoth` copies on PATH (also warned after an update), and flag MCP registrations whose binary or `--db` vault disappeared. `run_command` accepts a workspace-relative `cwd`, which also repairs repeated workspace suffixes instead of failing with a raw shell "cannot find" error.
- **TUI `/delegate` uses the real provider-backed delegate path** on a worker thread instead of the old synthetic worktree/vault-proposal placeholder.
- **Hardened MCP probes and transports.** A missing `--db` vault is refused before launching doctor/verify probes (so no empty vault is created), `/mcps` marks missing-vault registrations broken, HTTP MCP clients refuse redirects, apply a connect timeout and cap reply bodies, and stdio MCP children are killed as a process tree on drop.
- **Live terminal view for runs.** Opening a Command/Run row in Work now opens a live terminal overlay with status, pid, exit, exact command, bounded streaming output, and `x` stop / `r` restart / `esc` back instead of dumping logs into the transcript. Jobs remember their program/args/cwd/env policy so restart is real.
- **Hybrid search candidate batching.** Fused search now batches candidate entity rows, access stats and revocation counts instead of per-candidate queries.
- **Parallel read-only tool batches and read-only delegates.** Consecutive safe reads (`read_file`, `search_text`, diagnostics, KG/vault reads) and read-only delegates execute on scoped threads with results landing in provider order; mutating or approval-requiring calls stay serial. Event lifecycle still reports every call and completion.
- **Map-reduce `/compact` and cancellable maintenance workers.** Large transcripts are split into bounded map chunks, summarised, and reduced instead of dropping the oldest messages; small sessions keep the single-shot prompt. `/compact` and `/recap` workers carry cancellation tokens, and Esc cancels them without touching the original session.
- **Append-only session persistence and cached UI context.** Repeated growing saves from a `SessionStore` append only the new JSONL rows (falling back to an atomic rewrite on rewind/compaction/external changes). TUI context reads reuse a cached vault/coordination section keyed by file identity and the already-resolved settings snapshot.
- **Sync merges all vault history.** Pull merge now carries `memory_links`, `relation_versions`, and remote `belief_events` (re-sealed onto the local chain with ids remapped and source provenance retained), alongside preserved relation `forgotten_at`.
- **In-round context budget protection.** Later tool rounds evict the oldest non-answer tool-result bodies to a re-callable status summary when the request would exceed the model's prompt budget, instead of overflowing mid-turn.
- **Session-level MCP reuse and out-of-band hosted tokens.** Agent MCP clients are pooled per Memnoth home across turns (config fingerprints still replace changed servers), and minted hosted bearers live in memory keyed by token env name instead of mutating `MEMNOTH_MCP_TOKEN` in the process environment.
- **MCP and sync hardening.** Agent-owned stdio MCP servers launch with a scrubbed environment (configured `env` still applies); tool schemas are cached once per provider kind; dense-corpus cache fingerprints include revocation/expiry counts; MCP incremental `update_file` rebuilds call relations; sync checkpoints WAL before safety copies, maps same-name open entities across machines instead of hitting a UNIQUE failure, and stops stalled uploads after eight retries.
- **Provider and context hardening.** One process-wide HTTP client reuses connections; unbudgeted requests skip full-body token estimates; Anthropic requests set prompt-cache breakpoints on system/tools; cancelled turns no longer send fallback requests. `/compact` and `/recap` bound their transcripts and note omitted older messages.
- **Vault history and incremental graph safety.** Entity merges close duplicate/self-loop relations instead of deleting them; revoke/supersede updates require the row to still be open; entity indexes cover `canonical_name` and `valid_from`; incremental `kg index` no longer deletes refs for unchanged files it skips; sync object uploads stop after eight stalled-offset retries. Sync merges now preserve observation predicate/object/forgotten/trust/episode/idempotency columns and relation recorded_at/provenance, Loopback graph expansion batches its edge query, fused hybrid-search candidate access/revocation boosts are fetched in two batched queries instead of per candidate, temporal candidates honor `invalid_at`, and vault listing fetches beliefs in one grouped query with expiry filtering.
- **Delegate hardening.** Child specs honoring `memory: none` drop vault tools, `start_run`/`run_control` map into child tool sets (blocked for readonly specs), `run.start`/`run.done`/`run.failed` lifecycle rows are written to the advertised child log, estimated child USD is priced from a 75/25 input/output split, and user/project spec cycles are checked after all layers load. MCP config files default to `0600` on Unix.

### Fixed

- **Work deck rows no longer count placeholder actions as runs or commands.** Empty work reports zero, and service commands started by the agent appear in `Commands` under their command line rather than the bare tool name. `start_run` is gated by the same read-only mode refusal as `run_command`.
- **MCP `mem_related` shows every connection once.** It followed outgoing relations only, so an entity that others point at looked unconnected, and with `hops` above 1 a cycle repeated the same relations. It now walks both directions and lists each relation once.
- **Failed or disconnected turns finish their streamed rows** instead of leaving `Turn · working` spinners behind.
- **MCP progress over stdio arrives while the tool runs.** Updates were held until the answer had been sent, so a long `kg_index` or `mem_ingest` looked frozen. They are now written as they happen and always before the answer, and a cancelled request stops reporting.
- **Unbudgeted provider requests no longer stringify their whole body for a token estimate.**
- Incremental `kg index` preserves references in unchanged files when another file introduces a new symbol. (#111)
- `kg search` ranks exact names and prefixes before applying its 5,000-row cutoff, so common fragments can no longer hide an exact match. (#114)
- Cloud sync preserves the project recorded in each saved session when the active project changes. Sessions saved without a project remain unassigned in the upload.
- `kg tree`, `kg search` and `kg query` treat underscores and percent signs in paths and name fragments literally. (#113)
- `kg callees` fills pages with call sites even when plain references come first. `kg refs`, `kg callers` and `kg callees` report truncation only when more results exist. (#115)

## [0.3.2] - 2026-12-26

### Added

- **A phone on the same Wi-Fi can use memnoth on the laptop.** `memnoth serve --phone` binds the LAN address with a fresh token for that run and prints a QR code. The page it opens lists chats, shows what was said in them, searches the vault and shows a belief's history. Traffic is plain HTTP, so use it only on a trusted network. See `docs/phone/README.md`.
- **`memnoth serve --allow-prompts` lets the phone page send messages to the model.** It is off by default. The model gets read-only vault and code graph tools, one message runs at a time, and a reply to a laptop chat continues in a `phone-N` copy.
- **The web MCP page now mirrors `/mcps` and can queue safe local changes.** In `/mcps`, `u` uploads the selected host's check with its state, scope, profile and device; `U` uploads the non-sensitive context snapshot (every host row and local server name/state); `A` applies changes queued from the web page for this device with the same local writers `/mcps` uses and reports applied/failed results back. `memnoth mcp apply` runs one pass, and `memnoth mcp watch` keeps applying queued changes as they arrive. Snapshots and checks carry only names, states, versions and timestamps — never paths, launch commands, environment values, arguments, results or credentials.
- **MCP usage is visible by client, server and tool.** Local `mcp-activity.jsonl` rows are reduced to content-free daily aggregates (calls, errors, total/max/p95 latency) and synced to `POST /api/v1/mcp/usage`; agent-routed third-party `mcp_call` runs now record their server, verdict and measured latency. Local/stdio MCP stays free — this is observability, not credits.
- **The chat agent can inspect and change coding-agent MCP hosts.** `mcp_hosts` reports each supported host's Memnoth registration state without reading secrets, and `mcp_host_control` connects, disconnects, enables, disables or checks one host behind an approval card using the same writers as `/mcps`.
- **Hosted MCP supports one-click OAuth installs.** With `MEMNOTH_MCP_AUTHORIZATION_SERVER` set, the MCP server's protected-resource metadata points clients at the control plane's OAuth 2.1 authorization server (`/api/v1/oauth/*` with PKCE, Client ID Metadata Documents and dynamic-registration fallback). Cursor, VS Code and Goose links on the MCP page complete browser sign-in and receive a scoped one-hour hosted bearer without copying tokens; local stdio MCP is unchanged.
- **One-click MCP pairing starts a background companion.** `mn mcp connect [CODE]` accepts a raw pairing code or a `memnoth://connect?code=...` link (auto-signing-in when needed), pairs this computer, uploads its first context snapshot, starts a detached `mn mcp watch` companion, and keeps device presence, snapshots and usage fresh while applying web-queued changes automatically; `mn mcp disconnect` stops the companion and unpairs the device. The companion sends only a hashed install fingerprint, a friendly device name, platform, CLI version, project id, pairing code and heartbeat - never hostname, paths, usernames or credentials. The Windows installer registers the per-user `memnoth://` URL handler and Linux installs an xdg desktop handler, so **Open Memnoth** on the MCP page launches pairing directly; the copyable command remains the fallback.

### Changed

- **Turn footers are shorter and quieter.** Settled answers show only elapsed time, tool count, compact token total and one clickable `evidence ▸` affordance; plain replies with no tool calls have no footer, throughput and belief counts move into the Evidence overlay, and `cut at token limit` stays visible when it applies.
- **Thinking shows a live three-line tail by default.** While reasoning streams, Auto mode previews the latest three wrapped lines and collapses to the one-row `Thought for …` header once settled; expanding with `ctrl-r` or a click still opens the full block.
- **The header stays on narrow terminals.** The workspace name and the live state or chosen session name remain visible at every drawable width; the branch, hairline and secondary cells yield first instead of dropping the whole row.
- **The composer is a full text editor.** Draft text can be selected with the mouse or `Shift`+arrows/Home/End, copied with `Ctrl+C`/`Ctrl+Shift+C`/`Ctrl+Insert`, cut with `Ctrl+X`/`Shift+Delete`, pasted as text with `Ctrl+Shift+V`/`Shift+Insert`, edited with word/line deletes (`Ctrl+Backspace`, `Ctrl+Delete`, `Ctrl+W`, `Ctrl+U`, `Ctrl+Shift+K`), moved by word (`Ctrl+Left/Right`), and undone/redone with `Ctrl+Z` / `Ctrl+Shift+Z` or `Ctrl+Y`.
- **Chats carry auto-generated titles instead of `chat-N` filenames.** Session pickers, `/rewind`, the home activity strip, the header and the terminal title derive a concise title from the first substantive prompt (skipping slash commands and bare greetings when a real topic follows). Empty chats read `New conversation`, and generated filenames stay internal for `--resume`.
- **Context usage is visible on narrow chat screens.** Below the context-rail width, tall screens reserve one quiet, right-aligned strip above the composer with a five-cell bar, percentage and `used/window` tokens; shorter screens fold `ctx 23%` into the footer row without spending a transcript row. The home brief hides the meter, window-only readings drop the extra word (`ctx 1.0m`), warning starts at 70%, error with `!` at 90%, and clicking the meter opens `/context`.
- **Code edits render inline as calm diffs.** `write_file` and `edit_file` cards show a line-numbered red/green preview with quiet syntax tint. A finished edit or write opens its Work group and the full change (up to 400 lines) by default; `o` or a click folds it, and a manual fold later in the same turn is remembered. Read exhibits, passing commands, and reasoning keep their compact defaults. Replaces the forensic claim/strata view. `write_file` calls now become cards instead of the bare `Write file … · completed · 1 line` row.
- **The scrollbar hugs the right edge.** Its thumb uses a right-edge glyph in the reserved last column instead of a left-edge block that looked one cell inset.
- **The agent knows its tools and uses them deliberately.** Every turn now carries a playbook generated from the tools actually on the wire: pick the narrowest tool, batch independent read-only calls, never repeat an identical call, use the code graph and search before whole-file reads, read exact lines before editing, verify code changes, discover MCP tools before calling them, delegate independent slices, and stop once the evidence answers the question.
- **Delegation renders as one calm, animated chat row.** The delegate tool call becomes the child's live card in place (`Scout working ? 2.4s`, task line, current activity) with a spinner in the glyph column; when the child returns or fails it settles in the same row with the arrow arrival shimmer and at most two stats (`Scout finished ? 4.2s ? ~2.1k tok`), separated by air and expandable for the returned detail. A late tool result no longer duplicates or overwrites it.
- **`/compact` draws an in-chat compaction card and compacts the live session.** It checkpoints first, summarises through the configured model with no tools, replaces the working history with the summary plus the exact tail (carried into following turns), files a `tui` loss record, lowers the context meter, and settles the card as `Compaction ? 790.3k in ? 3.1k out` followed by the summary markdown (ten-line preview, `o` or click expands); while it runs the card spins with `Compacting ? 1.2s` and the summarising scope.
- **Work, Models and Agent screens are redesigned for power developers.** The Work switcher uses clean counted tabs, compact rows with clear hierarchy, contextual detail without dead columns, and a minimal footer; the Models browser is flatter and scannable with a slim provider rail and tidy detail facts; the Agent Deck and Focus views drop noisy eyebrows and run-on headers for calm rows, quiet counters and a tidier inspector/composer.
- **`/mcps` becomes three clear surfaces: Hosts, Servers and Live.** `/mcps` opens on Hosts with a summary line and calm two-line rows per coding agent; the selected-row inspector shows state, scope, profile, config path, vault, launch command, backup and verify result, while the hosted endpoint/token line no longer occupies every tab and `g get token` stays available on Hosts. Servers merges Catalog, Wired in and Agent MCPs under one source filter (`All`, `In hosts`, `Memnoth agent`, `Suggested`), keeps the agent's own switch distinct from host config state, and shows a target picker before installing a suggested server instead of silently writing into every host. Live remains the journal tail and is one tab away (`/live` still opens it).

### Fixed

- **`mn cloud sync` backs off on upload failures instead of retrying every 100 ms forever.** Retryable errors (5xx, 429 and network failures) now retry at most 3 times after the first attempt with exponential backoff (2s, 4s, 8s), printing each retry to stderr. When the budget is exhausted — or the error is non-retryable — the session stays in the sync queue with its attempt/error history, other queued sessions are left untouched, and the command reports the pending upload and returns instead of hanging the terminal.
- **Removing a person asks first.** `mn org remove-member` and `mn teams remove-member` now name the person they would remove, accept `--dry-run` to report without writing, accept `--yes` for automation, and refuse rather than act when stdin cannot answer — the contract `mn teams delete` and `mn projects delete` already follow. The org question states that the person's project grants and API keys go with the membership. A dry run or a cancellation sends no request at all. In the session the flag must be typed (`--yes`, or `--dry-run`), because the prompt cannot read the terminal the session owns.
- **Code-graph brace scanning handles block comments, raw/multiline strings and template literals across lines**, and the Python extractor no longer ends a body on an unindented comment-only line.
- `bench kg-verify` now counts only `calls` and legacy `call` edges in `callers` and `callees`. The `refs` query still includes all incoming references (#90).
- **Routine Windows and compound commands no longer trigger approval cards.** Shell redirections (`2>&1`, `&>`) are no longer split as command separators, and the builtin allow list now covers routine Windows/PowerShell inspection, `cargo check/clippy/fmt`, `npm` scripts, and `git add/commit`; Windows recursive deletes, `format`, and `diskpart` ask instead of falling through.
- **Bundled code graph extracts TypeScript, TSX, JSX, and JavaScript declarations.** `memnoth-codegraph` now uses the shared tree-sitter queries for supported files instead of only Astro and a tiny Rust/Python lexical scan, labels `.tsx`/`.jsx` accurately, and no longer fabricates placeholder `calls` edges from file order. MCP `kg_why` now answers path queries from the CLI graph too.
- **`kg outline` keeps same-named nested modules apart.** A declaration joins the innermost declaration that owns its container by source range, so two `mod shared` blocks under different parents no longer pool their functions under the first one; languages without a reliable range keep the name-only match.
- **A click anywhere in the composer moves the caret there.** Clicks on the gutter, past the end of a line or on an empty row place the caret at the nearest text position, and a double click selects the word under the pointer.
- **A resumed session opens in the folder the terminal started in.** The saved working folder is restored only when it is the launch folder or a folder inside it, so a session that last ran in another project no longer replaces the directory the terminal opened in; a saved parent folder is ignored the same way.
- **The bare `/cd` card can reset to the launch folder.** The card always lists `r reset to <folder>`, including inside a leaf folder that has no subdirectories, and returns to the folder the terminal opened in.
- **`kg` extraction no longer mistakes braces inside string literals, char literals, or `//` comments for structure.** Brace counting skips quoted strings and escaped characters, `'{'`/`'}'` char literals, and line comments, so declarations close on the correct line and later symbols keep the correct container; the extractor tests now assert the corrected ranges instead of the old behavior.
- **Every coding agent can now disable and re-enable Memnoth MCP from `/mcps`.** OpenCode (nested `disabled` / legacy `enabled`), Claude Code (per-project `disabledMcpServers`) and Codex (`enabled = false`) flip the host's native switch; Cursor, Zed, VS Code and Gemini have no switch field, so disabling removes the entry from the host config and parks the exact JSON entry under `~/.memnoth/mcp-parked.json`, and enabling writes it back. OpenCode JSONC toggle and disconnect now splice the target field/entry so comments and peer servers survive, Claude's inspector states that its switch applies only to the current project, and a dev-run registration points at the stable `MEMNOTH_DEV_LAUNCHER` (`MEMNOTH_MCP_REGISTER_BIN` overrides; `MEMNOTH_MCP_BIN` stays the probe/test override) instead of a snapshot binary that a rebuild prunes.
- **`write_file` follows the same approval matrix as `edit_file`.** Build and Debug turns run local workspace writes receipted without an approval card, Accept-edits and Auto waive them, Plan permits only its plan-document write, and a readonly delegate spec can no longer grant `write_file`.

## [0.3.1] - 2026-12-21

### Added

- **Up and Down move through multiline prompts and prompt history in the TUI.** While editing a multiline prompt, Up moves the caret to the previous line at the same column, and Down moves it to the next line, clamping to a shorter line. Up on the first line recalls the previous prompt; Down moves forward through history and back to the draft. The arrows never edit or submit the prompt.
- **Full-file writes and structured diagnostics.** The agent can now call `write_file` to create or replace a complete UTF-8 file inside the workspace with the same mode/approval matrix, workspace confinement, 256 KiB cap, and write receipts as `edit_file`. It can also call `get_diagnostics` to get structured file, line, column, severity, code, and message details from tree-sitter syntax checks and optional language-server type/lint diagnostics, with clean files reported as `clean: true`. Existing `edit_file`, `read_file`, and `run_command` are unchanged.
- **Bun as an install path.** The package can be installed with `bun add -g @astrivya/memnoth` as well as npm, and the website's install bar offers both beside the curl installer. Bun's default global layout is detected as a package install, and the `/update` package hint now names both `npm install -g @astrivya/memnoth@latest` and `bun add -g @astrivya/memnoth@latest`.
- **File writes and commands ask first, while Plan stays read-only.** Sessions default to Ask autonomy: edits and commands wait for approval, while Plan refuses source writes and answers code requests in fenced chat blocks. The composer border names only the active turn's mode (`PLAN`, `BUILD`) and never appends autonomy, so a queued mode switch cannot look like the running turn's mode.
- **Local MCP activity syncs directly to Cloud.** Calls recorded in `~/.memnoth/mcp-activity.jsonl` across all local MCP hosts are aggregated into UTC daily counts and synced idempotently from TUI session lifecycle, `mn mcp serve`, `mn cloud sync`, and the new `mn mcp sync` command. The Local MCP card reads this dedicated counter instead of session event payloads.
- **Theme picker previews the full composer.** All nineteen palettes are selectable by id or label from `/theme` and `mn set-theme`; the picker keeps the composer visible and previews each palette's mode border and prompt accent before applying it. Dark palettes paint a pure black `canvas` with a light-black `#1a1a1a` surface for user prompt bands, fenced code blocks, cards, and overlays; the composer and completion dropdowns stay on the page canvas, with the composer framed by its mode-colored border. Fenced code blocks use readable text ink on the raised surface.

### Fixed

- **OpenCode connect, scope moves, and disconnect work across both of its config formats.** OpenCode 2.6 writes `mcp.servers.memnoth` into `opencode.json` even when an `opencode.jsonc` exists, and also reads legacy top-level `mcp.<name>` entries with an `enabled` switch. Status, discovery, enable/disable, and removal now merge both files and both shapes, user-scope disconnect removes from `~/.config/opencode` instead of the bare home directory, and the Connect-host tab shows and toggles the entry at the selected scope.
- **Local MCP accounting no longer depends on TUI session windows.** Direct daily sync covers external MCP hosts such as OpenCode, Claude Code, Codex, and Cursor even when no TUI session is open, and avoids concurrent-session double counts, resumed-session attribution, and ended-session freezing.
- **MCP test fixtures stay out of the real activity ledger.** Unit tests no longer append fixture calls to the developer's `~/.memnoth/mcp-activity.jsonl`, and workspace keys normalize Windows path spellings without hashing the vault database path as a workspace.
- **Hosted MCP usage reports survive transient ingest failures.** The gateway retries transient failures with backoff using the same stable event ID, so retries cannot double count or double charge.

## [0.3.0] - 2026-12-15

### Added

- **Commands, findable where you type them.** The inline slash dropdown is now the single command surface: a fixed shortlist on an empty `/`, everything else one typed query away with exact matches first, and only commands that actually run or open a screen in-session are offered. The separate palette window is retired (Ctrl+K opens the dropdown), `/commands` folds into `/help`, `/live` opens MCP traffic, and `mn --help` lists 312 feature verbs under `Features:` with internal ticket codes removed from help text. A fully typed command is no longer painted twice.
- **Screens for the work that needs one.** `/inbox` is now the Review hub (Memories, Drafts and Consents tabs; `/dreaming` opens Drafts), `/memory` shows the live vault timeline with contradiction flags, and `/mcps` gains a Live tab streaming MCP calls from every connected coding agent with per-host filters and a stats strip. `/evidence` opens empty with guidance instead of refusing a bare command.
- **Case File tool cards.** Transcript tool calls render as evidence cards on a spine: superseded text stays visible as ghost lines, changed words carry the accent, repeat edits stack as excavation layers, and a fold ruler scrubs between the old and believed text. Reads group into exhibits; shell runs fold to one quiet line. `[ui] tool_cards` turns the cards off.
- **Connect a coding agent without leaving the session.** The `/mcps` Hosts tab connects one host at a time (code profile), verifies the written config with a real handshake (tool count, latency, version skew), toggles global/project scope where the host supports it, disconnects cleanly, and can index the workspace. A `[get token]` action on the hosted endpoint mints the cloud MCP bearer in place (sign-in first when needed) and reports expiry or the top-up path.
- **The MCP server indexes and explains itself.** Read-only servers may build the derived code graph while vault writes stay refused; a fresh repo workspace auto-indexes on first connect; `kg_status` aggregates indexed sub-repos at a multi-repo root; Astro components contribute frontmatter symbols. New `memnoth_status` (workspace, vault health, stale file names, unattributed share) and `search_all` (memory, facts, code and files reconciled in one call, with mismatch warnings) tools, a `memnoth://guide` resource, next-step hints instead of dead ends, fuzzy entity resolution with paging in `vault_history`, provenance auto-filled at ingest (client, source, git commit), and ISO dates in `vault_asof`.

- **Clarification questions are answered by choosing, not typing.** When a person asks the agent to keep asking questions until it understands a requirement, the agent writes the options on their own lines, numbered (`1) ...`) and ending with a write-your-own choice, never inside the question as a comma list. Both numbered and lettered (`A) ...`) menus are read. In the TUI those options become selectable rows under the question: a number key, arrow plus Enter, or a click sends the chosen answer, and `Other` opens an editable draft for a custom reply. A question that printed its alternatives in a trailing `(e.g., ...)` aside or in a `..., or X?` comma list inside the sentence is offered the same way. The agent keeps asking follow-ups until the requirement is clear; questions that genuinely need an explanation stay open-ended.

### Fixed

- **The agent recovers from fixable application errors instead of stopping.** A non-zero `run_command` exit is now treated as a recoverable failure, and the turn keeps up to 24 extra tool rounds while that failure is open so the model can diagnose it, edit the affected file, retry the command, and verify success. The wrap-up instruction no longer tells the model to stop calling tools while an error is unresolved. The repeated-failure guard now refuses only the identical failing call, not the whole tool, so a changed argument or a retried command can still recover the turn.
- **Shift+Enter adds a line in Windows terminals too.** Windows terminals send `Enter` and `Shift+Enter` as the same bare carriage return, or send the literal `\n` a rebinding produces (which ConPTY hands back as `Ctrl+Enter`), so both submitted the message. The physical Shift key is sampled for the bare form and the `Ctrl+Enter` / newline forms are recognised as the same edit, so `Shift+Enter` inserts a newline under the cursor while `Enter` still sends.
- **A Windows paste is an edit, not a send.** Windows has no bracketed paste, so a clipboard arrives as a burst of key events and its trailing newline used to submit the message. A run of keys faster than a person types is now inserted at the composer, the clipboard's final newline is dropped once the run stops, and `Enter` sends only when the person presses it.
- **MCP server tests pass under plain `cargo test`.** Graph-tool tests now share one trusted workspace root with a private directory per test instead of repointing a process-global environment variable. The four `kg_*` tests that passed under `nextest` but failed when `cargo test -p memnoth-mcp` ran them in parallel now pass in both.
- **Release provenance tolerates a transient Sigstore outage.** Both keyless attestation steps retry once after an upstream 5xx (a `502 Bad Gateway` from Rekor blocked the otherwise green v0.2.8 release), and the job still fails closed if neither attempt succeeds.
- **The first-run tour stays dismissed.** The tour was presented twice: once before the first frame (the fix for a typed `/org` becoming "next page") and again when the deferred launch work landed. On a loaded machine the second presentation reopened a tour the person had already closed with Esc, so the next keystrokes fed the tour instead of the prompt. It is now presented only before the first frame; the launch plan no longer carries an `onboarding` step.
- **`/context` opens the context screen.** The overlay existed but no slash parse arm constructed it, so typing the command fell through to unknown-command; it now opens the screen and appears in the dropdown.
- **Dependency security updates.** `jsonwebtoken` moved to 10 with the aws-lc backend (the rust-crypto backend would have reintroduced a vulnerable `rsa` in production), the dev-only `rsa` dependency moved to 0.10, and `prometheus` moved to 0.14 so the bundled `protobuf` is the fixed 3.7.2. Windows CI builds the crypto C builder without NASM (`AWS_LC_SYS_NO_ASM=1` on the compiling jobs).

## [0.2.8] - 2026-12-11

### Fixed

- **SLSA build provenance attestation.** The release workflow pinned `actions/attest-build-provenance@v1`, whose Sigstore transparency-log calls now fail with HTTP 500, blocking the release-ready gate after every other job passed. Pinned to v4.2.2 by commit SHA, matching the other pinned actions in the workflow.

### Changed

- **CI test partitioning.** Linux and macOS test jobs split three-way and the lint/generated cache keys split (`rust-lint`, `rust-generated`), shortening the critical path on the tagged commit.

## [0.2.7] - 2026-12-10

### Added

- **OpenCode Console and OpenCode Go.** Two presets, one shared `OPENCODE_API_KEY`: Console (`https://opencode.ai/inference`, pay-as-you-go; `zen`/`opencode-zen` are aliases) and Go (`https://opencode.ai/inference/go`, subscription with included usage; Go/Go Plus/Go Teams are plan tiers on the one Go preset, not separate providers). Go requests carry a stable `x-opencode-session` header. Turn URLs resolve to `.../v1/chat/completions` without duplicating `/v1`.
- **Mistral refresh.** Current model IDs (`mistral-large-4-0`, `mistral-small-latest`, `ministral-*`, `codestral-latest`), exact Large/Small pricing, and deprecated IDs filtered out of discovery.
- **Command Code.** The `command-code` preset (`https://api.commandcode.ai/provider/v1`, `CMD_API_KEY` with `COMMAND_CODE_API_KEY` alias) with live model discovery filtered to Chat-Completions-capable routes and opt-in ZDR through the existing `[provider.headers]` map (`x-cmd-zdr: 1`).

### Changed

- **Provider identity is the preset.** Receipts, usage, `/connect`, `/models` and onboarding now distinguish `opencode-console` from `opencode-go` instead of collapsing both gateways to the OpenAI wire kind; `zen`/`opencode-zen` receipts resolve to Console. Keys still live in the keyring/`{env:VAR}` references, never in config.
- **One provider list.** `memnoth-provider-config` no longer carries a second stale catalogue; it projects the registry, so there is one source of truth for presets, aliases, credential slots and billing.
- Entitlement errors are explicit and host-only: 401 bad/revoked key, 402 enable billing or allowance exhausted, 403 plan/entitlement restriction, 429 back off. OpenCode Go is shown as included usage, never with an invented per-token price. Only models on supported OpenAI-compatible wires are offered; Anthropic-only and Google-native gateway models are filtered out rather than failing silently.

### Fixed

- Anthropic turn URLs no longer duplicate `/v1` (`/v1/v1/messages`); `mn config set provider.kind` accepts every supported kind via `Kind::parse`; `mn setup` can no longer write the rejected `memnoth` kind or mark an unwritten provider step complete.
- Connect probe and turn URLs share one derivation from the preset models endpoint, so OpenCode, Mistral and Command Code all reach `.../chat/completions` correctly for both shell and streamed turns.
- **`/cd` is faster, safer and easier to drive.** Preview and confirm now resolve the destination once, canonicalize each boundary root once, and read the trust store once per move; the target is rechecked (including symlink hops) before any trust grant is written. Windows drive-relative paths (`C:foo`, bare `C:`), rooted `\foo`, `~user` refusal, leading `%VAR%`/`$VAR` expansion, verbatim-local vs UNC handling, and a resume fallback that no longer re-adds the current root are all handled. Bare `/cd` and `/pwd` report trust state and the previous root; Tab completes directories in `/cd <fragment>`; Ctrl+C cancels a pending move decision.
- **Question cards align.** Options share fixed number, label and description columns with hanging indents; only the selected label takes accent ink while its description stays muted; multi-select shows a picked mark inside the label column; the card chrome matches the approval card.
- **Plan mode asks instead of forcing.** Open questions go through the `ask_user` card (including a chat-only, no-plan-file choice) rather than prose bullets, and writing a plan file is optional.
- **Stale MCP tool names expire.** A server that fails to connect or list tools drops its cached tool names, so the next prompt hint never advertises tools that server no longer offers.

## [0.2.6] - 2026-12-10

### Added

- **`/cd` and `/pwd`.** Move the session to another workspace without touching the process cwd. Absolute, relative, `~` and `-` paths; canonicalization with symlink-hop boundary checks; idle-only atomic moves; untrusted destinations show what would activate and offer *move & trust*, *move restricted* or *cancel*. The graph, sandbox config, MCP spawn, jobs, completions and mentions all follow the session root. Both verbs are user-only ΓÇö never model tools.
- **Compact question cards.** The agent's choice card is sized to its content, keeps every option numbered, and no longer fills the terminal with empty rows.

### Changed

- **A calmer transcript with room to breathe.** A user turn is one ash-toned card in white text: a single `Γ¥»` on the first row, a blank aligned gutter on wrapped rows, padded top/bottom rows and an unbanded gap before the next entry. The answer gets a blank row before its pace line. Reasoning in the default view no longer streams raw tails and repeated equal-duration headers collapse. A failed stream settles its thinking row and shows a two-line, host-only error with the next action.
- **Robust scrolling.** Page/Home/End and the wheel use exact cached visual-line counts (including the new padding rows); a reader scrolled up keeps their place while new agent work lands, and only their own turn snaps to the bottom. Resize, `/clear`, session switches and `/cd` clamp and reset selection; the scrollbar thumb is proportional to the real content. Idle frames reuse wrapped rows through a revision-keyed cache.
- **Flexible `/models` search.** Partial words, out-of-order tokens, provider names and single-character typos find models now; results are ranked exact ΓåÆ prefix ΓåÆ substring ΓåÆ subsequence ΓåÆ typo so a person who does not know a model's full name can still find it.
- **Less agent overthinking.** Local writes are described as applied and receipted in Build/Debug with the approval card as the single confirmation in Ask; a direct request is consent, so the model no longer spends an `ask_user` card re-asking permission. Repository checks are required only for code changes, not for making a folder. Delegates no longer get "roughly 18 rounds" narration prompts.
- **Truthful graph answers.** MCP graph tools stamp `lexical`, `kg_status` reports real stale counts and truncation/wrong-root, a single gitignore-aware walker drives indexing and staleness, `callees` are scoped to the declaration's container, and CLI explore/snippet output is bounded before the 4,000-character tool clip.
- **Honest MCP compatibility.** The agent speaks standard `initialize`/`tools/list` to third-party servers as well as memnoth's fast `server/discover`, sends hosted bearer tokens and the CSRF proof, validates chat-supplied URLs before any config write, refreshes tool caches, and scopes `mcp restart` to recorded PIDs.

### Fixed

- **Vault decisions stay attributable and bi-temporal.** CLI history uses the engine's overlap-windowed facts; supersede copies keep provenance and recorded time and close+reopen edges instead of rewriting history; belief events are written in the same transaction; export/import preserves valid/recorded time; audit records the actor and verifies the chain on resume; both CLI and MCP `vault asof` walk the same lineage.
- **MCP ledger and privacy.** Calls to external servers now appear in `mn mcp activity --json` with the `memnoth` caller and no arguments/results; team vault names are confined under `<home>/teams`; the ledger compacts by age.
- **Graph correctness.** `kg_status` no longer reports zero stale files; wrong-root and truncated indexes are named in status, doctor and the TUI; an unindexed workspace returns `call kg_index` instead of an empty answer that reads as absence.
- **Oversized project policy is no longer silently dropped** ΓÇö it is bounded and marked with a truncation note.

## [0.2.5] - 2026-12-10

### Added

- **Zero-friction install.** Both one-line installers now install into a writable directory that is already on PATH when one exists, so `mn` works immediately and in new shells with no profile edit or terminal restart. A shell profile / User PATH write remains only as a fallback. `--no-path` and `MEMNOTH_NO_PATH=1` still opt out, and checksum and signature verification are unchanged.
- **Transcript user band.** User turns now render on the ash-toned surface band in the live transcript (including wrapped continuation rows). Tool activity stays grouped and long transcripts still build widgets only for the visible viewport.

### Changed

- **Faster startup.** The clap tree is built once, the harness handshake runs after argument parsing and is skipped for pure output verbs, and the first TUI frame no longer waits on vault preparation, graph status, onboarding, provider discovery, account/project lookups, reporting or the update thread. Those reads start immediately after the first draw. `mn --version` never constructs an AppContext.
- **Honest update status.** `/update` names the manifest version, channel and release host it actually read. A package install is pointed at `npm install -g @astrivya/memnoth@latest` instead of being told "no update is available" when npm has a newer build. `dist.sh` and the npm assemblers refuse to publish a bundle whose manifest or vendored binary disagrees with the release version.
- **The perf gate compares like with like.** The RSS baseline records its Cargo profile and platform; the 10% relative check only runs when both match the baseline. Absolute ceilings still bound every run. Evaluated against the release profile the CI job actually measures.

### Fixed

- **Windows self-update into an npm package no longer fails at the final move.** The new binary is staged beside the destination before the rename (so a different-volume `%TEMP%` cannot break it), a short retry absorbs transient antivirus or npm file locks, and a failed move restores the previous binary instead of leaving only `memnoth.exe.old`. The MCP server uses the same staged path.
- **Install logs no longer disappear.** The PowerShell installer no longer calls `exit` under `irm ΓÇª | iex`, which terminated the host shell and scrolled every line away; progress is now plain newline-terminated milestones on both platforms, and the final line gives the exact `mn --version` check.
- **`mn` is reachable after a one-line install** on POSIX too: a single idempotent PATH export is written only when no existing PATH directory was usable.
- **`/uninstall` no longer fails with `Access is denied`.** On Windows any binary a live process still holds (the MCP server, an `.old` copy, or the running CLI) is scheduled for deletion after this process exits, with retries, instead of failing the whole uninstall.
- **`mn privacy show-data` matches the published inventory.** Local MCP call counts and opt-in web research are now enumerated in `OUTBOUND_PATHS`, and the guard requires both names.
- **The first-run tour is on the first frame again.** Deferring it made a `/org` or `?` typed immediately after launch become a tour keypress; the tour is I/O-free and now opens before the draw, while every slower launch read still waits.
- **A corrected 0.2.4 note:** the ash band and viewport windowing shipped; the answer frame and word labels mentioned in the previous release note did not and are not claimed here.

## [0.2.4] - 2026-12-10

### Added

- **Web research tools.** `web_search` and `web_fetch` are available to memnoth's own agent and to MCP clients when `MEMNOTH_WEB_RESEARCH=1`: Exa when `MEMNOTH_EXA_API_KEY` is set, otherwise keyless DuckDuckGo HTML; Jina reader or a guarded direct GET for pages. Results are bounded, labelled by source, and private/loopback targets are refused.
- **Mode switching during a turn.** `Shift+Tab` changes the mode while the model is generating; the running turn keeps its original contract and the new mode applies from the next prompt or follow-up.
- **A calmer transcript.** Tool activity collapses into counted rows, turns are separated by whitespace, and long transcripts only build widgets for the visible viewport. An ash-toned user band and a structured answer/word-label treatment were planned here; the band landed in 0.2.5, the other two did not ship.
- **A structured approval card** with an eyebrow, its own command band, the reason, the question and labelled `y` / `n` / `esc` chips. The Agent Deck now has section eyebrows, aligned counters and collapsed repeated tool/error rows.
- **Delegation reliability.** Out-of-round turns return a bounded evidence summary instead of failing; one wrap-up nudge arrives late in the budget; a repeated failing tool call is named and then blocked; delegated agents receive a compact tool guide.

### Changed

- **First interactive launch in a workspace records trust** instead of asking for it. Headless runs still refuse without `--trust-folder`. Build / Debug / Review auto-approve local workspace operations; Ask / Plan stay read-only and refuse writes without a prompt. External MCP, cloud and team operations keep their consent gate.
- **No command queue.** A line submitted while a turn is running steers it immediately: the previous answer is discarded and the new line starts now. The footer says `enter steer`.
- Explorer, historian and librarian specs now answer by roughly 18 rounds and use file-discovery tools before `read_file`.

### Fixed

- A delegated agent that repeated the same invalid `read_file` call no longer burns 24 rounds on it; the failure is surfaced once and the agent is told to change approach.
- Cancelling or steering a turn settles the thinking row: it stops ticking, keeps a final duration and stays visible as the record of the turn.

## [0.2.3] - 2026-12-09

### Added

- **MCP usage is attributable to the calling agent.** The local activity ledger records the client name from `initialize`, a workspace hash, a call id and the outcome. TUI `/stats` shows a **BY CALLING AGENT** panel; `mn mcp activity --json` exposes the same numbers to scripts. No arguments, results or paths are recorded.
- **`/mcps` now shows connection truth.** `d` runs `initialize` and `tools/list` against each registered host, showing protocol, server version, tool count and read-only state; `X` unregisters a host; duplicate `memnoth-*` entries are surfaced. `linked` no longer means "healthy" without a probe.
- **`context_package`, `decision_review`, `maintenance` and a receipt-based `handoff` are MCP prompts.** Each is gated by the profile and read-only state it needs, so a host is never handed a recipe for tools the server refuses.
- **`mn mcp add --token-env <VAR>` keeps a hosted bearer out of Codex's config.** The host reads the variable instead; other hosts refuse the flag rather than silently writing a token.

### Changed

- **Local MCP counts travel in every privacy mode.** They are content-free tool counts for the calling workspace, and session reports now filter calls by a workspace hash so a concurrent agent cannot be attributed to the wrong conversation. Activity retention is seven days (5,000 calls), not 500 lines.
- **`MEMNOTH_MCP_STRICT_VERSION=1` refuses a mismatched server.** The updater swaps the CLI and `memnoth-mcp` together; an old server beside a new CLI is a fault, not a tolerated difference.
- **`MEMNOTH_MCP_REQUIRE_CSRF=1` adds an opt-in same-origin header check to hosted HTTP POSTs.** Ordinary bearer-only MCP clients are unaffected.

### Fixed

- **Team-vault MCP tools now require `mcp:team-vault` and a per-user principal.** The scope helper existed but was never enforced; static bearers can no longer query shared memory.
- **MCP prompts no longer recommend unavailable tools**; `mn mcp logs` reads the event fields the server actually emits, and support bundles carry content-free MCP counts.

## [0.2.2] - 2026-12-09

### Added

- **Updates replace every shipped component.** `mn update` now unpacks and swaps the bundled `memnoth-mcp` server alongside the CLI; `kg` and `vault` travel inside the CLI binary. `--rollback` restores the server's `.old` slot with the CLI's, so a rollback cannot leave a new CLI talking to an old server.
- **`mn version --components` names what is installed.** It reports `cli`, `kg`, `vault` and the MCP server with the version each one reports and where it was resolved. `--components --json` carries the same rows.
- **Release notices reach shell users too.** An interactive `mn` command checks once a day and prints the notice on stderr; pipes, JSON and version/update verbs stay quiet. After an update the cache records the installed release so the notice does not repeat, and the TUI masthead clears it in the running session.
- **`Alt+M` opens the model browser** from the composer; `Ctrl+M` still works, and both are named in the footer and help.
- **The first-run model page lists the whole provider catalogue.** The ladder is searchable with `/`, scrolls with a rail, and includes the local routers; keyless presets activate without asking for a key. Hosted presets outside the original three can now take a pasted key.
- **The tour's progress hairline carries the `memnoth` brand and uses short dashed station marks**, so the bar stays one quiet row.

### Changed

- **`mn update --check` and the update receipt name their components.** The check shows the current and target versions for the CLI/graph/vault binary and for the bundled server; the receipt says exactly which components moved.
- **Windows rollback waits for the swap to land** before it reports success, instead of handing a deferred shell command a couple of seconds to finish.
- **The selected row in `/models` is no longer underlined**; the `Γû╕` glyph and bold ink carry the selection.

### Fixed

- **The update rehearsal and local-release test cover the server.** Both stage an archive with `memnoth-mcp` and assert its `.old` slot after the swap and its absence after a rollback; the old rehearsal only shipped the CLI and could not catch a stale server.
- **Effort levels set in config are honoured by the model browser.** A model whose endpoint declares no levels can still be given `provider.reasoning_efforts`; the arrows and detail strip now read that override instead of reporting "no effort". A gateway-routed Claude model still reports no effort by design ΓÇö sending `reasoning_effort` through an OpenAI-compatible gateway answers 400.

## [0.2.1] - 2026-12-08

### Added

- **Turn modes and autonomy are separate axes.** `Shift+Tab` cycles Ask / Plan / Build / Debug / Review and `Ctrl+.` cycles ask / accept-edits / auto. Each mode is defined by what it refuses: Plan writes only `plans/*.md`, Debug needs a reproduction before a fix, Review cannot edit what it reviews. The mode and autonomy are stamped onto every approval record so an audit can tell what a turn was for.
- **A standard provider catalogue with native local endpoints.** Twenty presets live in one registry, now shared by `connect`, `/connect`, `/models` and the first-run tour. Ollama, LM Studio, vLLM, LocalAI, LiteLLM and llama.cpp work without an API key; a custom router can set its auth style, extra headers, model-discovery path and a private-network endpoint behind an explicit opt-in. Headers never enter reports, receipts or errors.
- **A first-run tour, a question card and a Vault surface.** The five-stage tour persists which stages were completed or skipped; `ask_user` offers multiple-choice questions with a recommended answer and a typed own answer; the Vault screen shows current beliefs with their windows and origin, never struck-through history.
- **New agent tools.** `search_text` finds a literal string where `kg search` matches names only, `run_command` runs a policy-gated check with a timeout and process-tree kill, `create_dir` makes a folder, and `ask_user` asks the person instead of guessing.

### Changed

- **`vault asof` keeps its beliefs when a fact is remembered.** A summary is now attached only to a newly created entity; superseding an existing one left its accepted facts on the closed version and made `asof --name` answer with none.
- **Theme palettes are contrast-checked.** Every ink is lifted to a measured WCAG ratio on both surfaces without changing a theme's hue, and transcript glyphs no longer share one mark for the user and the answer.
- **Workspace edits tolerate real files.** Reads take a bounded prefix instead of failing on a large file, `old` snippets match across CRLF/LF, empty files are allowed, and missing parent directories are created after approval.

### Fixed

- **`vault remember` returns the belief on recall.** A first fact now becomes the entity's summary, so recall no longer shows a name and a score with a blank column.
- **Unknown subagents are refused before a model call** instead of spawning a generic child under a role nobody described.
- **Stale generated docs are held to the registry.** The command reference is regenerated rather than hand-edited, and the contract checks remain in CI.

## [0.2.0] - 2026-12-05

### Added

- **Projects, Teams and Organization are action-first.** Each tenancy page prints one single-key chip per verb and opens a one-line form in place instead of hiding commands behind a palette. The organization page lists and reads members, lists pending invites, and prefills the selected user or invite id for role and withdrawal. `f` starts a file chat for the selected project using the open session, `b` and `p` open the team's board and presence panels, and clicking a row selects it while clicking the selected row opens its detail.
- **The home masthead says beta.** The version line reads `memnoth v0.2.0 beta` during the beta.

### Changed

- **Telemetry is on by default during the beta.** A fresh install reports session, heartbeat and graph-size metadata until `mn telemetry off` writes `privacy.telemetry_enabled = false`; an explicit `false` still wins. The help text, registry row, generated surfaces and `OPEN_CORE.md` say the same thing.
- **GitHub Dark Dimmed is the default palette.** The duplicate `/session` surface is gone and the approval overlay is an inline card.

### Fixed

- **Stream truncation no longer edits the answer.** A truncated reply reports once on the stats line instead of ending with a `(stream ended with length)` paragraph in the transcript.
- **Directory clicks land on the row under the pointer.** List rows render one screen line each and the teams table records its scroll offset, so a click cannot select a wrapped continuation line or a team that has scrolled out of view.
- **Project use assigns in place.** Applying the selected project assigns the open session instead of echoing a slash command.
- **The commands overlay keeps full-width command names below 60 columns.**

## [0.1.8] - 2026-12-04

### Added

- **The home screen offers the new release.** When the background check finds one, the masthead shows `v0.1.7 ΓåÆ v0.1.8  /update` beside the running version, so updating is a visible next step instead of something to remember.
- **Every new Cloud account gets its own project.** Onboarding creates the personal org and its first project together, named after the person who created the account. Enabling multi-org on the hosted plane stops a shared deployment org from naming everyone's first project after whichever account opened the console first.
- **`/mcps` can install from the catalog.** `Enter` writes the selected server's verified HTTP endpoint or stdio command into every detected host, beside the entries already there. `Space` turns a registered server on or off, and on a suggested row it installs and enables it. Vendors' interactive setup scripts are never executed.
- **The vault is ready when the session starts.** Launching the TUI creates a missing vault and applies schema migrations to an existing one, just as launch keeps the code graph current, so the first vault command no longer starts with `vault init`.

### Fixed

- **Shift+Enter inserts a newline.** The terminal is asked for disambiguated Enter modifiers, so a multi-line draft no longer sends on the first line. Ctrl+J remains the fallback for terminals that cannot report the modifier.
- **Paste is an edit, not a send.** A pasted line keeps its text and drops the single trailing newline a clipboard adds instead of submitting the message. Line endings are normalised and newlines inside the pasted block stay.
- **A stale update mirror is not called current.** `/update` now says when the running build is newer than the published one and names the mirror as stale, instead of reporting `0.1.3 is up to date` while a newer release exists.

## [0.1.7] - 2026-12-04

### Changed

- **npm releases are tokenless.** Both packages publish from the tagged workflow through GitHub Actions OIDC and trusted publishing, with provenance and no stored npm token. This release validates both registrations end to end.

## [0.1.6] - 2026-12-04

### Fixed

- **Release notes no longer trip their own honesty gate.** The 0.1.5 note called the target org "signed-in"; the gate reads that as a signing claim. It now says "your org", and the release-note test passes.

## [0.1.5] - 2026-12-04

### Changed

- **Directory operations are on the page.** The Projects, Teams and Organization tabs expose their commands in a visible controls strip with Alt shortcuts and click targets, instead of hiding them behind a palette or a remembered verb. The footer keeps `Esc chat` visible at 80 columns.
- **The CLI is BYOK-only.** Managed inference is no longer offered as a provider kind; `provider.kind = "memnoth"` is refused with the supported local options. Your model provider key is the only path, and its bill stays yours.
- **Two npm packages with clear jobs.** `@astrivya/memnoth` now ships the whole product ΓÇö `memnoth`, `mn`, and the matching `memnoth-mcp` beside them ΓÇö while `@astrivya/memnoth-mcp` ships only the standalone server. Both are published from the same release archives and verified after publish; the old `@astrivya/mcp` name is no longer updated.

### Added

- **Upload an MCP verification receipt.** `mn mcp test --upload` records the harness and server versions, negotiated protocol, advertised tool names, and this verifier's verdict against your org. Tool arguments, results, and prompt text never leave the machine.
- **Hosted MCP is metered from included credits.** Hosted calls draw on the plan's monthly credit grant at a fixed rate; local and stdio MCP stay free and unlimited. `mn mcp test --upload` is the explicit way to publish a verification receipt.
- **Progressive detail for public reports.** After the first sentence, `/issue` and `/bug` ask for steps, expected behaviour and what actually happened, one optional field at a time. The preview renders whichever sections were filled.
- **Structured feedback on the wire.** The TUI sends `surface`, version and OS separately from the message, plus the three optional sections, so the control plane can review and render a report without parsing prose.

## [0.1.4] - 2026-12-03

### Added

- **Local observability with `/stats`.** One TUI page reports the temporal vault, code-graph freshness, and MCP calls recorded by this installation, including the last twelve hours and the most-used tools. The agent also receives a concise vault summary so it can use remembered context deliberately.
- **MCP activity is recorded locally.** The MCP server writes a small JSONL ledger of tool name, success, and latency; nothing from tool arguments or results is stored, and `/stats` reads only aggregate counts.

### Fixed

- **`/issue` no longer fails with a 400 after changing category.** Opening the public tracker and then cycling to a private-only category used to submit `intent: note` with `visibility: public`, which the control plane correctly refused. Category cycling now stays on Bug/Feature while the destination is public.
- **Token-limit notices stay out of the answer.** A reply that reached the provider budget no longer ends with a bracketed `[stopped at max_tokens ΓÇª]` paragraph. The turn is marked as truncated and the TUI reports it quietly beside the usage stats; `ask --json` carries `truncated: true`.
- **A larger default reply budget.** `provider.max_tokens` now defaults to 4096 instead of 1600, so reasoning tokens on a normal turn are less likely to consume the whole answer.

## [0.1.3] - 2026-12-01

### Added

- **Cloud team activity in the home brief.** The team section merges the org's recent activity from `GET /api/v1/updates` with the local coordination board, newest first, so work on another machine appears beside local messages. The fetch is backgrounded and runs at most once a minute.
- **One-command install setup (opt-in).** `curl ΓÇª | bash -s -- --setup` (and the Windows one-liner with `--setup`) installs the release and then runs `mn setup --yes` once. Without the flag the installer behaves exactly as before. The installers also retry the same release path once against the canonical GitHub release host when the configured source fails; the switch is announced and the archive is still checksum-verified.
- **Honest setup report.** `mn setup` installs shell completions through the same public code path `mn completion install` uses, and reports `ready`, `not_ready` and an overall verdict with a reason for every step it could not complete. `--yes` accepts the safe defaults and never signs in or claims a skipped step was done.
- **Per-package CI splitting.** Windows test archives and jobs are split into small per-package scopes, release verification and npm publishing run as short separate jobs, and fuzzing runs as a parallel per-target matrix instead of one long job.
- **Install-surface automation gates.** CI verifies the published install surface after a release, and the post-publish check requires a signature on the artifacts.
- **Support-widget availability probe.** `GET /api/support/chat` reports `available: true` or `available: false` with `code: "support_unavailable"`, without exposing a key value, so the widget can check availability before a visitor types anything.
- **winget manifest auto-fill.** The release workflow writes a filled `dist/<tag>/winget.yaml` from the built Windows archive and fails if a placeholder survives templating. Publishing to winget-pkgs remains a human step.
- **One-click MCP deep links.** The landing page requests freshly minted per-user links from `POST /api/mcp/install` for Cursor and VS Code instead of pasting a static config into the URL, and offers manual host links when a link cannot be prepared. The CLI's one-click client configs were corrected with registration tests.
- **Offline replay verification.** A dry-run harness exercises paired-backup and purge replay offline. It is a dry run only: it ships no backup capability and does not close the live D33 gate.

### Changed

- **Docs and AGENTS drift corrections.** CLI docs now align install and MCP setup commands with the published release, list every setup step, and regenerate the command surfaces with them. Workspace agent guidance and operational docs were corrected to describe the shipped install and signing surface.
- **Symmetric production install routing.** Both `/install` and `/install.ps1` are routed from the host Caddy config to `/srv/memnoth-dist`, so they serve identical published bytes. The routes are versioned and validated, with URL smoke checks and a documented host-level override.
- **Guest invite expiry in client views.** Invite and membership responses carry guest `expires_at` timestamps, which the CLI surfaces so a caller can see when a guest's access ends.
- **Service-account sign-in.** Service accounts authenticate with an API key rather than an interactive device-flow session; `mn auth` keeps reading that key from the OS credential store.

### Fixed

- **MCP servers start under hosts with no terminal.** Local registration accepts `--trust-folder`, so a host that cannot answer the trust prompt still launches the server. Doctor now launches each client's stored argv, and Windows `cmd /C` shim arguments are quoted for cmd's parser.
- **Zed settings path no longer escapes a sandbox home.** `mn mcp add` resolved Zed's settings through `%APPDATA%` regardless of the home it was given, pointing a sandbox caller at the real user's JSONC file. The path is now a pure function of the supplied home, with tests for the sandbox boundary and for preferring an existing settings file.
- **Support widget no longer shows a broken composer when unconfigured.** When the assistant key is absent the widget reads the availability probe and shows an honest fallback instead of an input that cannot be used.
- **npm README onboarding phrases.** Restored the canonical onboarding phrases in the standalone MCP package README.
- **PowerShell 5.1 `--setup` binding.** The Windows one-liner passes `--setup` through the argument array instead of as a named parameter, so Windows PowerShell 5.1 does not reject it during parameter validation before the installer body runs.
- **Static marketing claims.** Landing and setup copy now says "One install" rather than "One binary", and the setup-section claims were corrected to describe what the installer actually does.
- **Release signing setup.** A minisign key is provisioned as a GitHub secret, pubkeys are checked in, and the release workflow installs minisign, bakes the pubkey into binaries and requires a signature in the post-publish check. This is source-side provisioning only: the already-published 0.1.1 release is still unsigned.

## [0.1.2] - 2026-11-21

The first minisign-signed release: `SHA256SUMS` is signed with the repository's
minisign key and the signature is embedded in `manifest.json`, so `mn update`
verifies an update before it installs it. OS-level signing remains conditional
on credentials (D4, known-issues ┬º9): macOS/Windows artifacts are unsigned in
this release and carry the documented Gatekeeper/SmartScreen caveat.

### Added

- Read-only `mn vault invariants` gate and MCP `vault_invariants` over the ten memory invariants; violations and un-runnable proofs fail closed.
- Two-clock `vault asof --knew <when>` / MCP `known_ms`: recorded time is independent of validity time, and unrecorded facts are excluded, not guessed.
- Hidden `/evidence` TUI verb and five-page overlay composing belief ΓåÆ author ΓåÆ approval ΓåÆ commit ΓåÆ impact with an honest measured/partial/not_recorded/stale vocabulary.
- Six deterministic, model-free benchmark verifiers (`mn bench trs-verify`, `kg-verify`, `handoff-verify`, `repoqa-verify`, `lme-verify`, `proof`); all are labelled diagnostics, not official scores.
- Additive vault schema v5 (predicate/object/trust/episode_id/idem_key) and a hash-chained belief-events ledger.

### Changed

- The billing entitlements response includes a `scim` flag alongside the other entitlement fields, so callers can see whether directory provisioning is available for the org.
- `mn mcp add` preserves Zed JSONC comments and unrelated settings; `mn update --rollback` can select a sanctioned previous version; sync import refuses a decrypted vault that fails its invariants.

## [0.1.0-beta.13] - 2026-11-21

### Added - Vault invariants

- `mn vault invariants [--json]` proves the ten memory rules (MI-1 ΓÇª MI-10) as read-only checks against the vault. Each row is a `pass`, a `violation` with an affected-row count, or `not_modelled` ΓÇö a rule the schema or write path cannot express is never counted as compliant. A clean vault exits zero; a seeded violation exits non-zero. The MCP surface exposes the same check as `vault_invariants`, so an agent and the CLI read the same ten rows.

### Added - Two-clock as-of

- `mn vault asof --knew <ms>` and the `known_ms` argument on the MCP `vault_asof` call add a second, recorded-time clock beside the existing valid-time `--at` instant. "What was true then" and "what we had learned by then" are now independent questions: the recorded-time cut filters observation materialization without moving valid time.

### Added - Deterministic TRS lane

- `mn bench trs-verify [--json] [--cases <file>]` runs a committed, fixture-based temporal-recall suite against the engine itself ΓÇö no model, network or API key ΓÇö and exits non-zero on a wrong answer. The committed `ci/data/trs-cases.json` passes; a seeded bad expectation fails the gate.

### Changed - Vault schema v5

- The vault migration is additive to schema v5: observations gain `predicate`, `object`, `forgotten_at`, `trust` (default 2), `episode_id` and `idem_key`, with a partial unique index on open `(entity, predicate)` beliefs. `user_version` is written as 5 only after every column, index and duplicate-resolution pass succeeds, so an older vault opens unchanged and a failed migration cannot claim the v5 shape. With `predicate` present, MI-3 becomes a real counted check; MI-6 and MI-10 stay `not_modelled` because the retraction and trust write paths still do not record the facts those rules require, rather than being reported as passes.

### Not included

- This is a source-side entry, not a signed release: no release was cut, no manifest was republished, and the published 0.1.1 artifacts remain unsigned.
- Not D33 / backups: backups stay disabled; no scheduled capture, key custody or live rehearsal.
- Not paired restore: the production graph upload ΓåÆ purge ΓåÆ restore round trip is still unverified.
- Not team memory: no team or cloud memory surface shipped here.
- Not PMF: no product-market-fit claim, reproducible scoreboard, or "#1" result.

## [0.1.1] - 2026-11-20

### Added

- Full-screen project and team browsers in the TUI, with a searchable Agent Deck roster and attention inbox and team detail inspection from the connected org view.
- Measured session usage in the TUI (`/usage` and `--json`): per-turn input and output, context occupancy and provider/model identity read from persisted receipts, with unknown fields kept distinct from measured zero.
- Live tool lifecycle rows in the Agent Deck: call identities, independent success/failure/interruption states, bounded redacted expandable results and a Ctrl-R affordance for the latest row.
- Durable per-project graph-sync revisions reserved before upload, with offline upload/restore/replay regression coverage.
- `@astrivya/mcp@0.1.1` published through npm trusted publishing with SLSA provenance; the `latest` tag resolves to 0.1.1.

### Changed

- Release builds are gated on generated command surfaces, the workflow has provenance write permission, and the Rust toolchain is pinned. MCP gateway images are built natively per architecture in parallel, with a Debian Bookworm GLIBC compatibility guard.
- Nextest runs are sharded across explicit slices with build reuse; test archives are cached and extracted at the workspace target path.
- MCP read-only behaviour relies on the inherited environment and preserves an explicit read-only launch setting.

### Fixed

- Legacy CLI graph schemas are read correctly during project sync; the paired upload/restore outcome itself remains unverified.
- Orphaned agent runs are distinguished from active ones, Agent Deck peeks stay visible, and an unavailable team detail context no longer breaks the view.
- Sampled session age is ignored in usage parity, and active and remaining context is shown in the usage report.
- The standalone MCP package includes its license; release assets are bound to their source tags and only generated assets are published.
- npm provenance metadata names the correct repository.

### Known issues

- The published 0.1.1 artifacts are unsigned: no minisign signature is attached, so `mn update` refuses to apply them. Signing is provisioned in source, but a new signed release has not been cut.
- D33 paired backups are a dry run only. The live Azure rehearsal, scheduled capture, key custody, a hard 30-day deletion guarantee and a full encrypted restore remain open, and backups stay disabled.
- PTY and screen-reader acceptance for the advanced TUI is open: five ConPTY tests are ignored on non-interactive hosts, and a real screen-reader pass has not been done.
- Zed settings are JSON-with-comments. `mn mcp add` will not rewrite such a file; it prints a snippet for the Zed Command Palette instead, so registration needs a manual step.
- winget publication is manual: CI fills the manifest from the built Windows archive, but a maintainer must open the winget-pkgs pull request.

## [0.1.0-beta.12] - 2026-11-19

### Added

- Filter for the Agent Deck attention inbox.

### Fixed - Release

- Grant release provenance write permission.
- Prepare beta 12 release.

## [0.1.0-beta.11] - 2026-11-19

### Fixed - Release

- Include the license in the standalone MCP package.
- Gate releases on generated command surfaces.
- Prepare beta 11 release.

## [0.1.0-beta.10] - 2026-11-19

### Added

- Full-screen project browser in the TUI.

### Fixed - Release

- Bind release assets to their source tags.
- Publish only generated release assets.
- Close the release SBOM loop.
- Prepare beta 10 release.

## [0.1.0-beta.9] - 2026-11-19

### Fixed - Release

- Run npm metadata and pack operations from the staged package directory.

## [0.1.0-beta.8] - 2026-11-19

### Fixed - Release

- Exercise standalone MCP package assembly with fixture archives and avoid
  Bash `nounset` expansion before the target variable is assigned.

## [0.1.0-beta.7] - 2026-11-19

### Fixed - Release

- Invoke the Bash-only standalone MCP package assembler with Bash in the
  release bundle job.

## [0.1.0-beta.6] - 2026-11-19

### Fixed - Release

- Made the standalone MCP package repository check case-insensitive so it
  accepts GitHub's canonical organization casing.

## [0.1.0-beta.5] - 2026-11-19

### Fixed - Release

- Regenerated the man page version footer so the published command reference
  matches this release.

## [0.1.0-beta.4] - 2026-11-19

### Fixed - Release

- The artifact smoke job now checks out the tagged source before validating the
  standalone MCP package metadata, allowing the multi-platform release to finish.

## [0.1.0-beta.3] - 2026-11-19

### Added - MCP

- The standalone `@astrivya/mcp` package now supports both the legacy stdio
  initialization flow and modern stateless discovery, with setup examples for
  Codex, OpenCode, Claude Code, and Zed.
- Registry setup now requests the vault path and the launcher accepts an
  explicit `MEMNOTH_BIN` override.

### Added - MCP

- `memnoth mcp add --local --db <vault>` registers a local stdio MCP server scoped
  to one explicit vault path. `--db` also resolves through `MEMNOTH_MCP_DB`.
  No cloud URL or token is written; the config contains only a local command line.
- `--allow-writes` opts a local registration into writes; without it the server
  runs `MEMNOTH_MCP_READ_ONLY=1` and mutating tools are refused before
  policy/approval. `mem_search`, `vault_asof`, `vault_history` and
  `vault_contradictions` remain callable in read-only mode.

## [0.1.0-beta.2] - 2026-11-07

### Added - Code graph

- `kg_index` is a tool the agent may call itself, and a graph question in a
  workspace that has never been indexed builds the graph before answering ΓÇö
  derived data, so it is not a change a person has to approve, and the answer
  says it was indexed just now rather than reporting it as if it had been there.

### Added - Projects

- `mn projects unassigned` prints the sessions no project has claimed, and `mn
  projects file <session>` files one under the project `mn projects use` stored
  (or `--project`). It writes the same row the console's assign button does,
  and the session screen's rail shows the project a session is filed under.

### Added - MCP

- `kg_callees`, `kg_def` and `kg_refs` ΓÇö direct callees of a symbol, the one
  definition it binds to, and every reference to it. A code question that used
  to start with a scan now starts with an answer, so the `code` profile is 26
  tools and `full` is 51 (both counts derived from `TOOL_PROFILES`, not typed
  by hand).

### Added

- `mn stats` answers from this machine's receipts when the cloud cannot: cache
  reads, per-turn cost and the hours worked are local facts, so a signed-out or
  offline machine gets a report instead of a sign-in error. The cloud row is
  still the authority for org-wide spend and both are compared on one line.
- The transcript renders the markdown the model writes ΓÇö headings, bullets that
  keep their indent when wrapped, fenced code and inline emphasis ΓÇö instead of
  showing the asterisks.
- The home screen lays itself out for the window it was given: a wide short
  terminal gets a strip, a tall narrow one stacked facts, and a value wraps
  instead of being cut at the frame edge. The scroll wheel moves the
  transcript, and the sessions overlay keeps a preview beside (or under) the
  list rather than making a conversation a blind pick.
- `/update` in the session screen: the same check `memnoth update` runs.
- `/whoami` in the session screen: the same verb as `memnoth auth whoami`, so
  the account, organisation, role and key deadline cannot be described two
  ways. `memnoth auth whoami` now reports when the key expires and how long that
  is from now; `memnoth auth status` prints the same line even when the server
  reported no deadline.

### Changed

- `mn update` installs the release archive it verified, unpacked the way the
  installer unpacks it, instead of running the download as an executable. The
  manifest records a digest per platform (`targets[].sha256`); a release-level
  digest could only ever be right for one of the five, so the older field is
  read only as a fallback. `MEMNOTH_UPDATE_BASE` points the updater at a
  staging host, and `mn update --version <v>` installs one named release.
- `memnoth auth login` prints the link and waits for a key instead of opening a
  browser: Enter opens it, `c` copies it, `q` cancels. The code, the link, the
  wait and the account are each reported as they happen instead of arriving as
  one block at the end.
- Signing in says *who* before it says *which organisation*: the credential is
  stored and the account named as soon as the web page approves, and the
  organisation follows as a second line.
- `/login` inside the session screen keeps its code and link on the screen,
  directly above the prompt, for as long as the wait lasts: the transcript's
  copy could be cleared or scrolled past, leaving a wait with nothing to act on.
  `ctrl-o` opens the link, esc cancels where the prompt is empty, and `/login`
  again cancels from any state ΓÇö so a code nobody approves stops being
  indistinguishable from a hang.

### Fixed

- `kg dead` reported nothing for a Rust repository: the filter accepted only a
  `function` kind and the extractor stores Rust functions as `fn`. Methods are
  no longer counted as unreferenced exports either ΓÇö a method is reached
  through its type, which turned the report into 737 rows of noise.
- `kg cycles` counted a mention as an import, and counted it backwards: the
  edge is now caller ΓåÆ callee, and a name declared in more than one file is not
  an edge at all. The report used to open with 2,156 one-symbol cycles.
- A reference report listed the same line twice when one line mentioned a name
  twice (`add(add(a, b), b)`); one row per place, not per mention.
- `install.sh` died on every clean machine under `set -u`: it read the unpacked
  binary's path before setting it. Windows also gets `memnoth.exe` and `mn.exe`,
  which is the name the rest of the system resolves.
- Sign-in no longer stretches its poll interval on every pending answer, which
  let an approval sit unnoticed for up to thirty seconds. The interval the
  server names is the cadence; only a rate-limited poll lengthens it.
- `memnoth serve` and `memnoth watch` print the port they bound rather than the
  one that was requested, so `--port 0` names a port a client can dial.
- `memnoth watch` closes a response with a clean FIN before the socket drops on
  Windows, where the previous close could surface as `ConnectionReset`.

## [0.1.0-beta.1] - 2026-11-02

### Added - Core Product

**Terminal Agent (`memnoth` / `mn`)**
- One binary for session, bi-temporal vault, and code graph ΓÇö local SQLite, no daemon
- Same brain over MCP for Cursor, Claude Code, Codex, and Zed
- Interactive TUI session with slash commands
- Session resume by name: `memnoth --resume <name>`
- Model provider support: Anthropic, OpenAI-compatible endpoints
- Config-driven provider/model/endpoint with environment variable overrides
- Every command prints transcript of tool calls (show your work)
- JSON output mode (`--json`) for all query commands
- Global flags: `--root`, `--vault`, `--namespace`, `--json`, `--quiet`, `--resume`

### Added - Bi-Temporal Vault

**Core Vault Operations**
- `memnoth vault init` ΓÇö create vault (idempotent, once per machine)
- `memnoth vault status` ΓÇö path, size, namespace, counts
- `memnoth vault remember <name> -- <fact>` ΓÇö record fact, decision, lesson, gotcha, or correction (confidence defaults to 0.9)
- `memnoth vault recall <query>` ΓÇö hybrid FTS + graph search across temporal windows
- `memnoth vault asof --at <when>` ΓÇö reconstruct beliefs at any instant (RFC 3339, date, or epoch ms)
- `memnoth vault history <name>` ΓÇö every version of one belief with close reasons
- `memnoth vault contradictions` ΓÇö explicitly revoked beliefs, both sides kept

**Temporal Semantics**
- Entities and relations carry `valid_from` / `valid_to`
- Observations carry the date they became true
- Correcting a belief closes old window and opens new one ΓÇö nothing overwritten
- Repeating same fact on same day is idempotent ΓÇö no duplicate corroboration
- Unknown fact kinds are refused rather than stored

### Added - Code Graph (Knowledge Graph)

**Indexing & Status**
- `memnoth kg index` ΓÇö incremental build/update from workspace (by file size + mtime)
- `memnoth kg status` ΓÇö what was built, when, staleness info
- Derived artifact: deleting `.memnoth/graph.db` is always safe

**Query & Impact**
- `memnoth kg impact <symbol>` ΓÇö definitions, references, tests, blast radius (1-hop)
- `memnoth kg search <query>` ΓÇö symbols by name (lexical)
- Structural index: line/regex extraction, lexical search, textual references
- Incremental indexing for fast subsequent runs

### Added - MCP Server

**Server & Profiles**
- `memnoth mcp serve` ΓÇö serve vault and graph over MCP (stdio; `--http` for loopback HTTP)
- `memnoth mcp doctor` ΓÇö registered clients, profiles, binary paths, selftest
- `memnoth mcp add --clients cursor,codex` ΓÇö write client MCP config (preserves existing)
- `memnoth mcp call <tool> --args '{...}'` ΓÇö single tool through dispatcher
- `memnoth mcp selftest` ΓÇö server's own initialize/tools/list probe

**Profiles (tool subsets)**
- `micro` (4 tools) ΓÇö smallest useful set
- `memory` (21 tools) ΓÇö vault including temporal quartet
- `code` (23 tools) ΓÇö code graph + filesystem/git toolbox
- `coord` (11 tools) ΓÇö multi-agent claims, tasks, messaging
- `full` (48 tools) ΓÇö everything
- `agent` (6 tools) ΓÇö agent session management, HTTP transport only

**NPM Package**: `@astrivya/mcp@0.3.0` (published with `--tag beta`)
- Bundles the server binary via npx launcher
- `npx -y @astrivya/mcp` ΓÇö fastest way to get MCP server

### Added - Diagnostics

- `memnoth doctor` ΓÇö complete system report: paths, stores, model, server, instructions, sandbox policy
- Prints actual paths (not names) so moved binaries show as missing paths

### Added - Architecture & Infrastructure

**Single Binary Distribution**
- Vendors 5 previously-external dependencies
- Includes `memnoth-mcp` in workspace (no separate binary needed for CLI)
- 5 release targets: linux-x64, linux-arm64, macos-x64, macos-arm64, windows-x64
- Installer verifies checksums, installs `memnoth` + `mn` symlink
- `MEMNOTH_INSTALL_BASE`, `MEMNOTH_VERSION`, `MEMNOTH_INSTALL_DIR` overrides

**Telemetry (ON by default)**
- `memnoth privacy` ΓÇö toggle telemetry on/off
- Default ON for product improvement
- Transparent about what is collected

**Configuration**
- `~/.memnoth/config.toml` ΓÇö provider, model, endpoints, cost estimates
- Environment overrides: `MEMNOTH_API_KEY`, `MEMNOTH_PROVIDER`, `MEMNOTH_MODEL`, `MEMNOTH_PROVIDER_BASE_URL`, `MEMNOTH_MCP_TOKEN`
- Per-machine vault (`~/.memnoth/vault.db`), per-workspace graph (`<workspace>/.memnoth/graph.db`)
- Sessions at `~/.memnoth/sessions/*.jsonl` (append-only)
- Namespace support for multiple vaults

**Security & Sandboxing**
- Approval-gated state changes: `vault_remember` and `edit_file` require confirmation
- File edits: workspace-relative only, exact byte-for-byte replacement, UTF-8 only, 256 KB max
- Deny globs for `.git/`, `.memnoth/`, and configurable patterns

### Added - Library Crates (11 published)

- `memnoth-engine` ΓÇö temporal graph + hybrid search
- `memnoth-session` ΓÇö JSONL turn log
- `memnoth-search` ΓÇö lexical code search
- `memnoth-coord` ΓÇö multi-agent claims and tasks
- `memnoth-context` ΓÇö instructions, budgets, compaction
- `memnoth-capability` ΓÇö one tool registry for every surface
- `memnoth-sandbox` ΓÇö deny-globs and policy plans
- `memnoth-mcp-auth` ΓÇö static bearer / HS256 / RS256
- `memnoth-mcp-client` ΓÇö MCP client (stdio + HTTP)
- `memnoth-protocol-v2` ΓÇö length-prefixed framing
- `memnoth-embedding-wasm` ΓÇö ONNX inference for WASM

### Changed

- Product renamed from "memnoth" to **memnoth** (mn = alias only)
- Version scheme: `memnoth` binary at `0.1.0-beta.1`, `@astrivya/mcp` at `0.3.0` (beta tag)
- MCP server crate moved back into workspace (vendored deps)
- All crate versions aligned to `0.1.0-beta.1` in workspace

### Infrastructure

- GitHub Actions CI on Linux, macOS, Windows
- Release workflow: builds 5 targets ΓåÆ dist.sh bundles ΓåÆ GitHub Release
- dist.sh produces: `dist/install.sh`, versioned archives + checksums, `latest/` copy, `SHA256SUMS`
- Website serves bundle at `https://memnoth.astrivya.ai/dist`

### Known Gaps (Documented)

- Production codegraph (tree-sitter parsing, resolved call edges, communities, semantic search) not in this repo
- Embeddings not built here; `kg search` stays lexical
- MCP server was separate binary; now included via vendored deps
- Control plane in `memnoth-cloud/` is separate and proprietary
