# Memnoth CLI Command Reference

Version: 0.3.2

---

## ACP

### `memnoth acp`

Agent Communication Protocol server mode

**Examples:**

```bash
memnoth acp
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## AGENTS

### `memnoth agents list`

List headless agents in the coordination room

**Examples:**

```bash
memnoth agents list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth agents run`

Run a headless agent task (not implemented in this build)

**Examples:**

```bash
memnoth agents run index the workspace
```

**Required arguments:**

- `--task` (string) — Task description

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth agents result`

Show the result of an agent run

**Examples:**

```bash
memnoth agents result w-abc123
```

**Required arguments:**

- `--id` (string) — Worker id

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth agents unpack`

Unpack an agent's result artifacts

**Examples:**

```bash
memnoth agents unpack w-abc123
```

**Required arguments:**

- `--id` (string) — Worker id

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## AUDIT

### `memnoth audit show`

List the most recent events

**Examples:**

```bash
memnoth audit show --limit 20
```

**Optional arguments:**

- `--limit` (integer) — Maximum events to print; 0 prints all (default: 50)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth audit verify`

Verify the hash chain and exit non-zero on the first break

**Examples:**

```bash
memnoth audit verify
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth audit export`

Write the trail unchanged as JSONL

**Examples:**

```bash
memnoth audit export --out audit.jsonl
```

**Optional arguments:**

- `--out` (string) — Destination file; without it the JSONL goes to stdout (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## AUTH

### `memnoth auth login`

Start device authorization flow (RFC 8628)

**Examples:**

```bash
memnoth auth login
```

```bash
memnoth auth login --no-browser
```

**Optional arguments:**

- `--no-browser` (bool) — Never offer to open a browser: print the link and wait for approval (default: false)
- `--with-token` (string) — Use a pre-existing API token (CI/paste path), skipping device flow (default: "")
- `--client-name` (string) — Client name to register (default: hostname-based) (default: "")
- `--tier` (string) — Requested tier (optional) (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth auth logout`

Revoke current token and clear local credentials

**Examples:**

```bash
memnoth auth logout
```

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth auth status`

Show authentication status: who, org, scopes, expiry

**Examples:**

```bash
memnoth auth status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth auth whoami`

Print identity one-liner

**Examples:**

```bash
memnoth auth whoami
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

## AUTOMATION

### `memnoth automation hooks install`

Install pre-commit hook for kg index

**Examples:**

```bash
memnoth automation hooks install
```

**Optional arguments:**

- `--force` (bool) — Overwrite existing hook (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth commit-msg`

Remove AI attribution from one commit message file

Installed as the Git `commit-msg` hook by `mn automation hooks install`. Removes AI co-author trailers and generated-with signatures, keeps human co-authors, DCO sign-offs and other trailers, and prints an advisory Conventional Commits note. Author and committer identity are never touched.

**Examples:**

```bash
memnoth commit-msg --file .git/COMMIT_EDITMSG
```

**Required arguments:**

- `--file` (string) — Commit message file Git passed to the hook

**Optional arguments:**

- `--strict` (bool) — Refuse the commit instead of rewriting the file (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth automation action init`

Generate GitHub Actions workflow for CI

**Examples:**

```bash
memnoth automation action init --kg-index
```

**Optional arguments:**

- `--name` (string) — Project name (defaults to directory name) (default: "")
- `--kg-index` (bool) — Include kg index step in workflow (default: false)
- `--sync` (bool) — Include cloud sync step in workflow (default: false)
- `--force` (bool) — Overwrite existing workflow (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth automation ci detect`

Detect CI environment

**Examples:**

```bash
memnoth automation ci detect
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth automation ci index`

Index code graph in CI

**Examples:**

```bash
memnoth automation ci index --full
```

**Optional arguments:**

- `--full` (bool) — Full re-index (ignore incremental) (default: false)
- `--no-embed` (bool) — Skip embedding generation (default: false)
- `--sync` (bool) — Also sync to cloud after indexing (default: false)
- `--force` (bool) — Force run even outside CI (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## BILLING

### `memnoth cloud billing`

Manage cloud billing and payment methods

**Examples:**

```bash
memnoth cloud billing
```

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth billing invoices`

Show billing history / invoices link

**Examples:**

```bash
memnoth billing invoices
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth billing plan`

Show current plan and quotas

**Examples:**

```bash
memnoth billing plan
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth billing limits`

Show rate limits and quotas

**Examples:**

```bash
memnoth billing limits
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

## BTW

### `memnoth btw`

Side question; not persisted in the transcript

**Examples:**

```bash
memnoth btw <question>
```

**Required arguments:**

- `--question` (string) — The side question

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## BUDGET

### `memnoth budget`

Show token budget usage

**Examples:**

```bash
memnoth budget
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CD

### `memnoth cd`

Change this session's working directory

**Examples:**

```bash
memnoth cd ../other
```

**Optional arguments:**

- `--directory` (string) — Absolute path, path relative to the session root, ~, leading %VAR%/$VAR, or - for previous

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## CLOUD

### `memnoth cloud login`

Authenticate with memnoth cloud

**Examples:**

```bash
memnoth cloud login --provider github
```

**Optional arguments:**

- `--provider` (enum) — Auth provider: github, zitadel, oidc (default: "github")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth cloud logout`

Revoke cloud credentials and sign out

**Examples:**

```bash
memnoth cloud logout
```

**Overlay:** `Confirm` | **Danger:** `LocalWrite` | **Auth:** `Cloud`

---

### `memnoth cloud status`

Show cloud authentication and sync status

**Examples:**

```bash
memnoth cloud status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth cloud sync`

Sync local vault and graph to cloud

**Examples:**

```bash
memnoth cloud sync --direction up
```

**Optional arguments:**

- `--full` (bool) — Full sync including history (default: false)
- `--direction` (enum) — Sync direction: up, down, both (default: "both")

**Overlay:** `Wizard` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth cloud profile`

Manage cloud profile settings

**Examples:**

```bash
memnoth cloud profile default
```

**Required arguments:**

- `--name` (string) — Profile name

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth cloud billing`

Manage cloud billing and payment methods

**Examples:**

```bash
memnoth cloud billing
```

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

## CODE

### `memnoth why`

Why this code is like this: belief, code, and supersession chain

**Examples:**

```bash
memnoth why rate_limit
```

```bash
memnoth why rate_limit --at 2026-09-01
```

**Required arguments:**

- `--symbol` (string) — Symbol to explain

**Optional arguments:**

- `--at` (string) — Read the vault as it stood at WHEN (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth impact`

What breaks if this changes: exact and likely callers, tests

**Aliases:** `kg.impact`

**Examples:**

```bash
memnoth impact rate_limit
```

```bash
memnoth impact --diff
```

**Required arguments:**

- `--symbol` (string) — Symbol or file whose blast radius to measure

**Optional arguments:**

- `--depth` (string) — How many reference hops to follow (default: "2")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## COMPACT

### `memnoth compact`

Compact context, keeping exact facts

**Examples:**

```bash
memnoth compact
```

**Optional arguments:**

- `--focus` (string) — What to focus the compaction on

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## COMPLETION

### `memnoth completion install`

Install shell completions for memnoth

**Examples:**

```bash
memnoth completion install --shell zsh
```

**Optional arguments:**

- `--shell` (enum) — Shell: bash, zsh, fish, powershell (default: "bash")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth completion show`

Print shell completions for memnoth

**Examples:**

```bash
memnoth completion show --shell bash
```

**Optional arguments:**

- `--shell` (enum) — Shell: bash, zsh, fish, powershell (default: "bash")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONFIG

### `memnoth config get`

Get a configuration value

**Examples:**

```bash
memnoth config get provider.model
```

**Required arguments:**

- `--key` (string) — Configuration key (dot-notation)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth config set`

Set a configuration value

**Examples:**

```bash
memnoth config set provider.model claude-sonnet-4-5
```

**Required arguments:**

- `--key` (string) — Configuration key (dot-notation)
- `--value` (string) — Configuration value

**Overlay:** `Confirm` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth config list`

List all configuration values

**Examples:**

```bash
memnoth config list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth config explain`

Explain where a configuration value comes from

Names the layer that supplies a key's effective value (config file, environment, or default), whether another layer overrides the file, and the command that would change it.

**Examples:**

```bash
memnoth config explain provider.model
```

**Required arguments:**

- `--key` (string) — Configuration key (dot-notation)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth version`

Print the version, build target and commit

The same version `--version` prints, with the build target and commit in `--json` so a bug report can name the exact artifact.

**Examples:**

```bash
memnoth version
```

```bash
memnoth version --json
```

**Optional arguments:**

- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth bench`

Run proof benchmarks (MTS-60, TRS, KG)

Run a pinned model against a committed task suite N times and report a 95% bootstrap confidence interval. Outputs a scoreboard JSON and an ablation matrix.

**Examples:**

```bash
memnoth bench run --suite mts --json
```

**Optional arguments:**

- `--suite` (string) — Benchmark suite: mts, trs, kg (default: "mts")
- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth help`

Print help, including hidden verbs with --all

`help` renders the visible surface, `help <verb>` renders one verb, and `help --all` lists every verb the build accepts, marking the hidden ones.

**Examples:**

```bash
memnoth help
```

```bash
memnoth help vault
```

```bash
memnoth help --all
```

**Optional arguments:**

- `--verb` (string) — Verb to describe (default: "")
- `--all` (bool) — Include hidden verbs (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth schema`

Print the command registry as JSON

The machine-readable form of every command specification, for generated clients and drift checks. `--check --output <file>` fails when the committed file disagrees with the registry.

**Examples:**

```bash
memnoth schema
```

```bash
memnoth schema --check --output docs/cli/schema.json
```

**Optional arguments:**

- `--output` (string) — Write to this file instead of stdout (default: "")
- `--check` (bool) — Compare --output against the registry (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## CONTEXT

### `memnoth context-compile`

Compile a task-context manifest into shown and trimmed pieces

Reads a task-context manifest JSON, lowers its candidates against the named target under the requested token budget, and returns one receipt per candidate: shown with its token charge and provenance, or skipped with the core's trim reason. Exact facts are preserved.

**Examples:**

```bash
memnoth context-compile --manifest manifest.json
```

**Required arguments:**

- `--manifest` (string) — Path to the task-context manifest JSON

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth context-verify`

Re-derive a settled turn's context receipt from its session file

Reads one settled turn from a session tape, re-hashes its recorded layer pieces, and reports whether the recorded prefix hash re-derives exactly. The report carries hashes, counts and reason labels only. Exits non-zero when the verdict is not rederived.

**Examples:**

```bash
memnoth context-verify session.jsonl
```

```bash
memnoth context-verify session.jsonl --turn 0
```

**Required arguments:**

- `--session` (string) — Path to the .jsonl session file holding the settled turn

**Optional arguments:**

- `--turn` (integer) — Zero-based receipt index; omitted selects the most recent settled turn

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth context search`

Unified cited search over vault beliefs and code graph symbols

**Examples:**

```bash
memnoth context search retry --scope all --type decision
```

**Required arguments:**

- `--query` (string) — What to look for

**Optional arguments:**

- `--scope` (string) — Source scope: all, vault or code (default: "all")
- `--type` (string) — Restrict to one belief or symbol type (default: "")
- `--as_of` (string) — Answer as of this instant (RFC 3339, date, epoch ms) (default: "")
- `--limit` (integer) — Maximum results to return (default: 10)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth context remember`

Record a belief with scope, provenance and confidence

**Examples:**

```bash
memnoth context remember decision retries capped at 3 --name RetryPolicy --scope payments
```

**Required arguments:**

- `--kind` (enum) — Belief kind
- `--text` (array) — The belief itself

**Optional arguments:**

- `--name` (string) — Entity name; derived from the text when omitted (default: "")
- `--scope` (string) — Scope the belief applies to (default: "workspace")
- `--confidence` (string) — Confidence, 0.0-1.0 (default: "0.9")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `Session`

---

### `memnoth context explain`

Explain provenance and source chain for a belief or code symbol

**Examples:**

```bash
memnoth context explain RetryPolicy
```

**Required arguments:**

- `--target` (string) — Vault entity id, citation, name or code symbol

**Optional arguments:**

- `--symbol` (string) — Explain this code symbol directly (default: "")
- `--id` (string) — Explain this vault entity id directly (default: "")
- `--as_of` (string) — Answer as of this instant (RFC 3339, date, epoch ms) (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth context pack`

Token-budgeted, cited context bundle across vault and code graph

**Examples:**

```bash
memnoth context pack retry backoff --budget 1200
```

**Required arguments:**

- `--task` (string) — The task to assemble context for

**Optional arguments:**

- `--budget` (integer) — Token budget for the pack (default: 1200)
- `--scope` (string) — Source scope: all, vault or code (default: "all")
- `--type` (string) — Restrict to one belief or symbol type (default: "")
- `--as_of` (string) — Answer as of this instant (RFC 3339, date, epoch ms) (default: "")
- `--limit` (integer) — Maximum candidates to consider (default: 20)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth context stale`

List beliefs whose linked files or symbols are missing from workspace/graph

**Examples:**

```bash
memnoth context stale
```

**Optional arguments:**

- `--name` (string) — Restrict to entities whose name contains this (default: "")
- `--scope` (string) — Restrict to one belief scope (default: "")
- `--limit` (integer) — Maximum stale rows to return (default: 100)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth context timeline`

Show bi-temporal revisions, supersessions, corrections and forget state for one entity

**Examples:**

```bash
memnoth context timeline RetryPolicy --limit 20
```

**Required arguments:**

- `--target` (string) — Vault entity id, citation or name

**Optional arguments:**

- `--limit` (integer) — Maximum history entries to show (default: 50)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth context diff`

Summarize changed files/symbols/call edges and vault belief changes since a git base or watermark

**Examples:**

```bash
memnoth context diff --base origin/main
```

**Optional arguments:**

- `--base` (string) — Git ref to diff against (defaults to HEAD) (default: "")
- `--since-ms` (string) — Epoch milliseconds to compare against instead of git (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth context distill`

Propose 1-5 candidate beliefs from a session transcript and workspace changes; dry run unless --apply

**Examples:**

```bash
memnoth context distill --session main
```

**Optional arguments:**

- `--session` (string) — Session name (defaults to most recent) (default: "")
- `--apply` (bool) — Store the proposed items in the vault (default dry run) (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `Session`

---

## CONTEXT-ACCESS-AUDIT

### `memnoth context-access-audit`

Show the context access audit ledger, recording the read itself

**Examples:**

```bash
memnoth context-access-audit
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## COUNTERFACTUAL

### `memnoth counterfactual`

Replay a named branch over a named trunk state

Reads a named scenario document, replays the branch overlay over the trunk declarations, and returns a receipt whose hash is a deterministic function of the recorded fields alone. Writes nothing.

**Examples:**

```bash
memnoth counterfactual --scenario scenario.json --trunk main@7 --branch port-fix
```

**Required arguments:**

- `--scenario` (string) — Path to a mn-counterfactual/1 scenario document
- `--trunk` (string) — Name of the trunk state to fork from
- `--branch` (string) — Name of the branch overlay to replay

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DELEGATION

### `memnoth delegate`

Delegate a task to a scoped subagent (requires a configured provider)

**Examples:**

```bash
memnoth delegate scout map auth entry points
```

**Required arguments:**

- `--name` (string) — Agent name
- `--task` (string) — Task description

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

## DIAGNOSTICS

### `memnoth doctor`

Report what is wired: paths, versions, profiles, clients

**Examples:**

```bash
memnoth doctor
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth drift`

Beliefs contradicted by current code/config/tests

**Examples:**

```bash
memnoth drift
```

```bash
memnoth drift --since 2026-01-01
```

**Optional arguments:**

- `--since` (string) — Only show contradictions since WHEN (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth simulate`

Dry-run plan with zero writes

**Examples:**

```bash
memnoth simulate rename foo to bar
```

```bash
memnoth simulate modify src/main.rs
```

**Required arguments:**

- `--change` (string) — Change to simulate: file path, symbol, or description

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## DOCS

### `memnoth docs`

Generate Markdown documentation from command registry

Outputs all command specifications as Markdown. Use --output to write to a file, otherwise prints to stdout. `--check` compares the file against the registry and exits non-zero when they disagree.

**Examples:**

```bash
memnoth docs --output docs/cli/command-surface.md
```

```bash
memnoth docs --check --output docs/cli/command-surface.md
```

```bash
memnoth docs
```

**Optional arguments:**

- `--output` (string) — Output file path (default: stdout) (default: "")
- `--check` (bool) — Compare --output against the registry; exit non-zero when stale (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ENV

### `memnoth env`

Explain environment keys: names and provenance only, values never shown

**Examples:**

```bash
memnoth env --names-only
```

**Optional arguments:**

- `--names_only` (bool) — Render only key names, without provenance rows or precedence prose (default: false)
- `--dir` (string) — Directory to look for a .env file in (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EXIT-RAMP

### `memnoth exit-ramp`

Import a code-index export as a reconciled receipt; secret-shaped records are quarantined by field name only

**Examples:**

```bash
memnoth exit-ramp export.json
```

**Required arguments:**

- `--path` (string) — Code-index export file to read and receipt

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EXPERT-ROUTING

### `memnoth expert-routing`

Consent-aware routing of a question to candidate experts; declines are blameless and no ranking is emitted

**Examples:**

```bash
memnoth expert-routing --question 'How should we retry?' --subject retry-backoff --candidates a.okafor --declined m.rivera
```

**Required arguments:**

- `--question` (string) — The question being routed
- `--subject` (string) — The subject the question is about; scopes every pair

**Optional arguments:**

- `--candidates` (array) — Consented candidate names (comma-separated)
- `--declined` (array) — Candidate names who declined disclosure (comma-separated)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EXPORT

### `memnoth export`

Export session transcript with tool calls and receipts

**Examples:**

```bash
memnoth export
```

**Optional arguments:**

- `--path` (string) — Where to write the export

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## EXTENSION

### `memnoth extension`

Extension management: new, list, uninstall, doctor

**Examples:**

```bash
memnoth extension list
```

**Optional arguments:**

- `--action` (string) — Subcommand: new, list, uninstall, doctor

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## FORGET-PROOF

### `memnoth forget-proof`

Forget verification: probe every named surface for a forgotten subject and name any surface still retaining it

**Examples:**

```bash
memnoth forget-proof --forgotten alice --surface vault:closed-row --surface kg:edge
```

**Required arguments:**

- `--forgotten` (string) — The forgotten subject to look for on every surface

**Optional arguments:**

- `--surface` (array) — A named surface as name:content; repeat for each surface to probe

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## GLOSSARY

### `memnoth glossary`

Sync glossary terms from the local vault, or accept or decline one proposal

**Examples:**

```bash
memnoth glossary sync
```

**Optional arguments:**

- `--action` (enum) — sync, accept or decline (default: "sync")
- `--term` (string) — Normalized term (accept/decline) (default: "")
- `--scope` (string) — Team scope id; organization scope when omitted (default: "")
- `--by` (string) — Who attests (accept) or decides (decline) (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## GOAL

### `memnoth goal`

Set or show the session goal condition

**Examples:**

```bash
memnoth goal
```

**Optional arguments:**

- `--condition` (string) — The completion condition to set

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HANDOFF

### `memnoth handoff`

Build a portable task handoff packet, or bundle a session when no task is given

**Examples:**

```bash
memnoth handoff retry backoff --budget 1200 --output handoff.md
```

**Optional arguments:**

- `--task` (string) — Task to build a handoff packet for
- `--budget` (integer) — Token budget for the handoff packet (default: 1200)
- `--output` (string) — Write the Markdown packet to this path (default: "")
- `--path` (string) — Where to write the session bundle (no task) (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HARNESS-COMPAT-MATRIX

### `memnoth harness-compat-matrix`

Report host compatibility against the bundled protocol manifest

**Examples:**

```bash
memnoth harness-compat-matrix --required-only
```

**Optional arguments:**

- `--protocol_version` (string) — Protocol revision to evaluate host handshakes against (default: "")
- `--required_only` (bool) — Restrict the matrix to the required first-wave hosts only (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## HOME

### `memnoth brief`

Session brief: primary action, pulse facts, quickstart

**Examples:**

```bash
memnoth brief
```

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

## IMPORT

### `memnoth import supermemory probe`

Probe an external memory export: shapes and counts, nothing written

**Examples:**

```bash
memnoth import supermemory probe --from-file export.json
```

**Optional arguments:**

- `--from_file` (string) — External export JSON file to read (default: "")
- `--api_base` (string) — Base URL of the external API (probe only) (default: "")
- `--external_namespace` (string) — External namespace to read over the API (not the vault namespace) (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth import supermemory dry-run`

Preview an external memory import with a reconciled receipt; nothing written

**Examples:**

```bash
memnoth import supermemory dry-run --from-file export.json
```

**Optional arguments:**

- `--from_file` (string) — External export JSON file to read (default: "")
- `--api_base` (string) — Base URL of the external API (probe only) (default: "")
- `--external_namespace` (string) — External namespace to read over the API (not the vault namespace) (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth import supermemory apply`

Import an external memory export as review proposals in the vault

**Examples:**

```bash
memnoth import supermemory apply --from-file export.json
```

**Optional arguments:**

- `--from_file` (string) — External export JSON file to read (default: "")
- `--api_base` (string) — Base URL of the external API (probe only) (default: "")
- `--external_namespace` (string) — External namespace to read over the API (not the vault namespace) (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## INCOGNITO

### `memnoth incognito`

Run a named session whose passing leaves no trace

**Examples:**

```bash
memnoth incognito
```

**Optional arguments:**

- `--name` (string) — Name of the in-memory session
- `--strict` (bool) — Use the strict incognito preset (default: false)
- `--namespace` (string) — Vault namespace to probe (default: "default")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## KEYMAP

### `memnoth keymap`

View and remap key bindings

**Examples:**

```bash
memnoth keymap
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## KEYS

### `memnoth keys list`

List keys in this org, including revoked ones

**Examples:**

```bash
memnoth keys list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth keys create`

Mint a key. The secret is printed once and never stored

**Examples:**

```bash
memnoth keys create --name ci --scope write
```

**Optional arguments:**

- `--name` (string) — A label so the key can be recognised later (default: "")
- `--scope` (enum) — The key's authority; the server decides the default (default: "read")
- `--project` (string) — Bind the key to one project id instead of the whole org (default: "")
- `--expires-in-days` (integer) — Stop working after this many days (server default: 90)
- `--never_expires` (bool) — Explicitly create a key with no deadline instead of the 90-day default (default: false)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth keys revoke`

Revoke one key by id

**Examples:**

```bash
memnoth keys revoke key_123
```

**Required arguments:**

- `--id` (string) — Key id, as `mn keys list` reports it

**Optional arguments:**

- `--yes` (bool) — Answer yes without asking (default: false)
- `--dry_run` (bool) — Show what would be revoked without revoking anything (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `Cloud`

---

### `memnoth keys revoke-all`

Revoke every live key in the org (owner or admin)

**Examples:**

```bash
memnoth keys revoke-all --yes
```

**Optional arguments:**

- `--yes` (bool) — Revoke every key without asking for confirmation (default: false)
- `--dry_run` (bool) — Count the live keys; revoke nothing (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `Cloud`

---

## KG

### `memnoth kg index`

Build or update the code graph from the workspace

**Examples:**

```bash
memnoth kg index --full
```

```bash
memnoth kg index --no-embed
```

**Optional arguments:**

- `--full` (bool) — Discard the previous graph and rebuild from scratch (default: false)
- `--no_embed` (bool) — Structure only: skip embeddings (default: false)

**Overlay:** `Wizard` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth kg viz`

Index if needed, then open the code graph

Updates a missing or stale index locally, then opens the offline graph viewer. Browse symbols by source folder, search declarations, filter kinds, and inspect textual mention links. Available in the session as `/kg viz`.

**Examples:**

```bash
memnoth kg viz
```

```bash
memnoth kg viz --limit 3000
```

**Optional arguments:**

- `--limit` (integer) — Maximum symbols to draw (100–6000) (default: 1800)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth kg status`

What was built, when, and how stale it is

**Examples:**

```bash
memnoth kg status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth kg impact`

What depends on a symbol: definitions, references, tests, blast radius

**Examples:**

```bash
memnoth kg impact PaymentRetrier --depth 3
```

**Required arguments:**

- `--symbol` (string) — Symbol name (e.g., PaymentRetrier, open_vault)

**Optional arguments:**

- `--depth` (integer) — How many hops of references to follow (default: 2)

**Overlay:** `Picker` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth kg search`

Find symbols by name

**Examples:**

```bash
memnoth kg search open_vault --limit 50
```

**Required arguments:**

- `--query` (string) — Name fragment

**Optional arguments:**

- `--limit` (integer) — Maximum symbols (default: 20)

**Overlay:** `Picker` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth kg semdiff`

Structural diff between two git revisions: symbols added, removed or changed

Snapshots two git revisions (a branch, tag, or sha) by indexing each from a temporary worktree, then reports the symbols added, removed or changed between them, with how each symbol's mentions moved. Changed means the stored declaration shape differs (kind, exported, or position). Uncommitted changes are in neither snapshot.

**Examples:**

```bash
memnoth kg semdiff main HEAD
```

```bash
memnoth kg semdiff v1.0 v1.1
```

**Required arguments:**

- `--base` (string) — Base revision: a branch, tag, or sha
- `--head` (string) — Head revision: a branch, tag, or sha

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## MCP

### `memnoth mcp serve`

Serve the graph over MCP (stdio by default, HTTP with --http)

**Examples:**

```bash
memnoth mcp serve --http --profile code
```

**Optional arguments:**

- `--http` (bool) — Serve over loopback HTTP instead of stdio (default: false)
- `--db` (string) — Vault to serve. Defaults to this CLI's resolved vault (default: "")
- `--profile` (enum) — Tool profile: micro, memory, coord, code, full, agent (default: "full")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp doctor`

What is registered, and where — profile, tool counts, client configs

**Examples:**

```bash
memnoth mcp doctor
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp add`

Write a client's MCP config for this server

**Examples:**

```bash
memnoth mcp add --local --clients claude,cursor,codex
```

```bash
memnoth mcp add --clients claude,cursor,codex --profile code
```

**Required arguments:**

- `--clients` (array) — Clients to write: claude, cursor, codex, zed, opencode. Comma-separated.

**Optional arguments:**

- `--profile` (enum) — Tool profile to register. Defaults to memory for --local, full otherwise. (default: "")
- `--url` (string) — Server endpoint. Defaults to the configured URL (default: "")
- `--token` (string) — Bearer token for the client's header. Defaults to $MEMNOTH_MCP_TOKEN. Never written to memnoth's own config. (default: "")
- `--token_env` (string) — Name of an env var the host should read the token from, for hosts with documented indirection (Codex); avoids writing the token into the client config (default: "")
- `--local` (bool) — Register a local stdio server against this vault instead of the cloud endpoint (default: false)
- `--team` (string) — Team vault to register a shared team vault path instead of the personal vault; requires --local (default: "")
- `--db` (string) — Vault path for local registration. Defaults to the configured vault (default: "")
- `--allow_writes` (bool) — Allow a local server to write beliefs; read-only otherwise (default: false)
- `--dry_run` (bool) — Show what would be written without touching a file (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth mcp call`

Call one MCP tool without a transport in front of it

**Examples:**

```bash
memnoth mcp call kg_status --args '{}'
```

**Required arguments:**

- `--tool` (string) — Tool name (e.g., kg_status, vault_asof)

**Optional arguments:**

- `--args` (json) — Arguments as a JSON object. Defaults to {{}} (default: {})
- `--profile` (string) — Profile that gates the call (default: "")
- `--allow_writes` (bool) — Allow a mutating tool against a read-only registration (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth mcp selftest`

Run the server's own initialize/tools/list/resources/list probe

**Examples:**

```bash
memnoth mcp selftest
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp manifest`

Print the machine-readable host manifest (one row per supported agent)

**Examples:**

```bash
memnoth mcp manifest --compact
```

**Optional arguments:**

- `--compact` (bool) — Emit compact JSON (default is pretty) (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp remove`

Remove a client's MCP registration

**Examples:**

```bash
memnoth mcp remove --clients cursor --token
```

**Required arguments:**

- `--clients` (array) — Clients to remove: claude, cursor, codex, zed, opencode, vscode. Comma-separated, or repeat the flag. Omit to remove from every detected client.

**Optional arguments:**

- `--token` (bool) — Also remove the token from the client's config (default: false)
- `--dry_run` (bool) — Show what would be removed without touching a file (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth mcp list`

List all registered MCP clients

**Aliases:** `clients`

**Examples:**

```bash
memnoth mcp list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp activity`

Show local MCP tool calls recorded by this machine's servers

**Examples:**

```bash
memnoth mcp activity
```

**Optional arguments:**

- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp sync`

Sync local MCP daily call counts to the cloud

**Examples:**

```bash
memnoth mcp sync
```

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth mcp apply`

Apply MCP changes queued from the web MCP page to this device

**Examples:**

```bash
memnoth mcp apply
```

**Optional arguments:**

- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `Cloud`

---

### `memnoth mcp connect`

Pair this computer with your account and keep it in sync in the background

Accepts a pairing code or memnoth://connect?code=... link, signs in when needed, registers this computer, uploads its first context snapshot, and starts the background companion that applies web-queued changes and refreshes presence and usage.

**Examples:**

```bash
memnoth mcp connect ABC123
```

```bash
memnoth mcp connect 'memnoth://connect?code=ABC123'
```

**Optional arguments:**

- `--code` (string) — Pairing code or memnoth://connect?code=... link from the web (default: "")
- `--name` (string) — Friendly name shown on the web (defaults to this computer's OS) (default: "")
- `--project` (string) — Project this computer reports to (defaults to this workspace's project) (default: "")
- `--foreground` (bool) — Run the companion watcher in this process instead of in the background (does not write a background PID) (default: false)
- `--interval` (integer) — Seconds between polls for web-queued changes (default: 2)
- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth mcp disconnect`

Stop the background companion and unpair this computer

**Examples:**

```bash
memnoth mcp disconnect
```

**Optional arguments:**

- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth mcp watch`

Keep applying web-queued MCP changes and refresh expiring hosted host tokens (Ctrl+C stops)

**Examples:**

```bash
memnoth mcp watch --interval 5
```

**Optional arguments:**

- `--interval` (integer) — Seconds between polls (default: 2)
- `--snapshot_every` (integer) — Seconds between automatic context snapshot uploads (default: 60)
- `--quiet` (bool) — Suppress stdout and log errors to mcp/companion.log (background mode) (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `Cloud`

---

### `memnoth mcp test`

Run tools/list and a real call to verify the server works

**Examples:**

```bash
memnoth mcp test
```

```bash
memnoth mcp test --clients cursor --upload
```

**Required arguments:**

- `--clients` (array) — Verify the registered local config of these host clients instead of the CLI self-check: claude, cursor, codex, zed, opencode, vscode, gemini. Cannot be combined with --profile or --allow-writes.

**Optional arguments:**

- `--tool` (string) — Tool to call for the real test (default: a no-argument read-only status tool the profile advertises) (default: "")
- `--allow_writes` (bool) — Allow a mutating probe tool against a read-only registration (default: false)
- `--profile` (string) — Profile to use for the test (default: "")
- `--upload` (bool) — Upload the result as a connection receipt after the local probe (requires sign-in) (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp token`

Mint an MCP bearer token from the cloud for this account

Mints a hosted MCP bearer for the signed-in account. Optional `--project` and `--team` context is carried into the token claims and omitted from the request body when absent.

**Examples:**

```bash
memnoth mcp token
```

```bash
memnoth mcp token --project 4f2a9c10-0000-4000-8000-000000000001
```

```bash
memnoth mcp token --team 7c9d1e20-0000-4000-8000-000000000002
```

**Optional arguments:**

- `--project` (string) — Cloud project id to bind into the token claims (default: "")
- `--team` (string) — Cloud team id to bind into the token claims (default: "")
- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth mcp refresh`

Refresh stored hosted-MCP bearer tokens in host configs

Mints one fresh hosted MCP token (with optional `--project`/`--team` context) and rewrites only the stored Authorization bearer for host entries already pointing at the hosted endpoint. Local stdio entries, non-hosted URLs and environment-variable token indirection are reported skipped and left untouched; the token is never printed. `mcp refresh` is the explicit refresh path for opaque tokens and hosts whose stored JWT is not near expiry; OAuth-capable hosts can instead use rotating refresh tokens. The `mcp watch` companion refreshes stored hosted JWTs shortly before expiry.

**Examples:**

```bash
memnoth mcp refresh
```

```bash
memnoth mcp refresh --clients cursor,codex
```

```bash
memnoth mcp refresh --project 4f2a9c10-0000-4000-8000-000000000001
```

**Required arguments:**

- `--clients` (array) — Hosts to inspect: claude, cursor, codex, zed, opencode, vscode, gemini. Comma-separated, or repeat the flag. Omit to inspect every detected host.

**Optional arguments:**

- `--project` (string) — Cloud project id to bind into the refreshed token claims (default: "")
- `--team` (string) — Cloud team id to bind into the refreshed token claims (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `Cloud`

---

### `memnoth mcp logs`

Show MCP server logs (agent events, lifecycle)

**Examples:**

```bash
memnoth mcp logs --tail 50
```

**Optional arguments:**

- `--session` (string) — Session to show logs for (default: all sessions) (default: "")
- `--tail` (integer) — Number of events to show from the end (default: 50)
- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp profile show`

Show the current active MCP profile

**Examples:**

```bash
memnoth mcp profile show
```

**Optional arguments:**

- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp profile set`

Set the active MCP profile

**Examples:**

```bash
memnoth mcp profile set code
```

**Required arguments:**

- `--profile` (enum) — Profile name

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth mcp exposes`

Show what tools each profile advertises

**Examples:**

```bash
memnoth mcp exposes
```

**Optional arguments:**

- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth mcp restart`

Restart the MCP server

**Examples:**

```bash
memnoth mcp restart
```

**Optional arguments:**

- `--server` (string) — Server name (for HTTP servers) (default: "")
- `--force` (bool) — Force restart even if not running (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## MEMORY

### `memnoth lineage`

Trace source to belief to decision to code, every edge dated

**Aliases:** `vault.explain`

**Examples:**

```bash
memnoth lineage rate_limit
```

**Required arguments:**

- `--entity` (string) — Entity whose provenance to trace

**Optional arguments:**

- `--depth` (string) — How many relation hops to follow (default: "3")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth why`

Why this code is like this: belief, code, and supersession chain

**Examples:**

```bash
memnoth why rate_limit
```

```bash
memnoth why rate_limit --at 2026-09-01
```

**Required arguments:**

- `--symbol` (string) — Symbol to explain

**Optional arguments:**

- `--at` (string) — Read the vault as it stood at WHEN (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth evidence`

Compose belief, author, approval, commit and impact for one subject

Five read-only pages over the existing why, lineage, receipt and impact backends. Every link states whether it was measured, partial, not_recorded or stale. Nothing is upgraded to a receipt on the strength of a session-only approval.

**Examples:**

```bash
memnoth evidence rate_limit
```

**Required arguments:**

- `--subject` (string) — Symbol or entity whose evidence chain to compose

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

## MERGE

### `memnoth merge`

Merge a child branch, surfacing belief conflicts

**Examples:**

```bash
memnoth merge <branch>
```

**Required arguments:**

- `--branch` (string) — The branch to merge in

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ONBOARDING

### `memnoth onboarding`

Replayable first-run onboarding card

**Examples:**

```bash
memnoth onboarding
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## ORG

### `memnoth org show`

Show the org: name, plan, your role, and its counts

**Examples:**

```bash
memnoth org show
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth org rename`

Rename the org (owner or admin)

**Examples:**

```bash
memnoth org rename Astrivya
```

**Required arguments:**

- `--name` (string) — The new display name

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth org members`

List the org's members

**Examples:**

```bash
memnoth org members
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth org add-member`

Add an existing account to the org by email

**Examples:**

```bash
memnoth org add-member dev@example.com --role admin
```

**Required arguments:**

- `--email` (string) — The address of an account that already exists

**Optional arguments:**

- `--role` (enum) — Role to grant: owner, admin or member (default: "member")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth org set-role`

Change a member's role: owner, admin or member

**Examples:**

```bash
memnoth org set-role usr_1 admin
```

**Required arguments:**

- `--user-id` (string) — The member's user id, as `mn org members` reports it
- `--role` (enum) — The new role: owner, admin or member

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth org remove-member`

Remove a member, their project grants and their keys

**Examples:**

```bash
memnoth org remove-member usr_1 --yes
```

**Required arguments:**

- `--user-id` (string) — The member's user id

**Optional arguments:**

- `--yes` (bool) — Remove without asking for confirmation (default: false)
- `--dry_run` (bool) — Report who would be removed; write nothing (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `Cloud`

---

### `memnoth org invites`

List pending invites

**Examples:**

```bash
memnoth org invites
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth org invite`

Invite someone by email; the link and code are shown once

**Examples:**

```bash
memnoth org invite new@example.com
```

**Required arguments:**

- `--email` (string) — The invitee's email address

**Optional arguments:**

- `--role` (enum) — Role the invite carries: admin or member (default: "member")
- `--project` (string) — Guest invite only: the one project it reaches (requires --access-level) (default: "")
- `--access_level` (string) — Guest invite only: level on that project (viewer, developer or admin) (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth org withdraw`

Withdraw a pending invite

**Examples:**

```bash
memnoth org withdraw inv_1
```

**Required arguments:**

- `--id` (string) — Invite id, as `mn org invites` reports it

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth org audit`

Show the org audit log (owner or admin)

**Examples:**

```bash
memnoth org audit --limit 50
```

**Optional arguments:**

- `--limit` (string) — Maximum entries to return (server clamps to 1-500) (default: "")
- `--action` (string) — Only entries whose action matches exactly, e.g. project.created (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth org orgs`

List the organizations this credential belongs to

**Examples:**

```bash
memnoth org orgs
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth org switch-org`

Switch the active organization for this credential, by slug as `mn org orgs` reports it

**Examples:**

```bash
memnoth org switch-org astrivya
```

**Required arguments:**

- `--slug` (string) — Organization slug, as `mn org orgs` reports it

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

## PLAN

### `memnoth plan`

Set or show the session plan

**Examples:**

```bash
memnoth plan
```

**Optional arguments:**

- `--name` (string) — Session name
- `--enable` (bool) — Enable plan mode (default: false)
- `--disable` (bool) — Disable plan mode (default: false)
- `--json` (bool) — Output as JSON (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PREFETCH

### `memnoth prefetch`

Shadow-mode predictive prefetch receipt from observed turn signals

Reads turn signals as a JSON array plus used, wasted and missed counters, plans candidates in shadow mode, and returns the receipt. Nothing is served or injected.

**Examples:**

```bash
memnoth prefetch --signals '[{"piece_ref":"a","kind":"fact","used":true,"at_ms":1}]' --used 1
```

**Optional arguments:**

- `--signals` (string) — Turn signals as a JSON array of {piece_ref,kind,used,at_ms} objects (default: "")
- `--used` (integer) — Offered pieces the next prompt actually used (default: 0)
- `--wasted` (integer) — Offered pieces that were given room but never used (default: 0)
- `--missed` (integer) — Needed pieces that were not predicted at all (default: 0)
- `--threshold` (float) — Selection threshold in 0.0..=1.0 (default: 0.5)
- `--min_support` (integer) — Minimum per-reference support before a candidate is emitted (default: 1)
- `--graph_generation` (integer) — Graph generation the candidates are compiled against (default: 0)
- `--git_head` (string) — Git HEAD the candidates are compiled against (default: "")
- `--vault_as_of` (integer) — Vault as-of time in Unix seconds the candidates are compiled against (default: 0)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PRIVACY

### `memnoth telemetry status`

Show telemetry status (what's collected, current state)

**Examples:**

```bash
memnoth telemetry status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth telemetry on`

Enable telemetry collection

**Examples:**

```bash
memnoth telemetry on
```

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth telemetry off`

Disable telemetry collection

**Examples:**

```bash
memnoth telemetry off
```

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth privacy status`

Show privacy status and what data leaves the machine

**Examples:**

```bash
memnoth privacy status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth privacy on`

Enable telemetry collection (default: on while telemetry is in beta)

**Examples:**

```bash
memnoth privacy on
```

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth privacy off`

Disable telemetry collection (no telemetry data leaves machine)

**Examples:**

```bash
memnoth privacy off
```

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth privacy mode`

Set privacy mode: metadata-only, balanced, open

**Examples:**

```bash
memnoth privacy mode metadata-only
```

**Required arguments:**

- `--mode` (enum) — Privacy mode: metadata-only, balanced, open

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth privacy show-data`

Show what data would be sent in a sync

**Examples:**

```bash
memnoth privacy show-data
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PRODUCT

### `memnoth update`

Check for and apply updates

**Examples:**

```bash
memnoth update --check
```

**Optional arguments:**

- `--check` (bool) — Only check for updates, don't apply (default: false)
- `--channel` (string) — Release channel to check/use (default: "")
- `--version` (string) — Specific version to install (e.g. 0.3.1) (default: "")
- `--no-verify` (bool) — Install without verifying the release signature (default: false)
- `--list` (bool) — List the versions this release host advertises, without installing (default: false)
- `--history` (bool) — Show the updates recorded on this machine, without installing (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth install`

Install this memnoth build into the install directory

**Examples:**

```bash
memnoth install
```

**Optional arguments:**

- `--force` (bool) — Force reinstall even if already installed (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth uninstall`

Uninstall memnoth

**Examples:**

```bash
memnoth uninstall --keep-state
```

**Optional arguments:**

- `--keep_state` (bool) — Keep configuration and state files (default: false)
- `--yes` (bool) — Answer yes without asking (default: false)
- `--dry_run` (bool) — Show what would be uninstalled without uninstalling (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `None`

---

### `memnoth setup`

First-run setup: vault, code graph, auth, MCP, provider, config

**Examples:**

```bash
memnoth setup --yes
```

**Optional arguments:**

- `--skip` (string) — Skip steps (comma-separated: vault,graph,auth,mcp,completions,provider,config,sandbox) (default: "")
- `--yes` (bool) — Accept defaults, don't prompt (default: false)

**Overlay:** `Wizard` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth open`

Open a deep-link to the memnoth cloud console

**Examples:**

```bash
memnoth open usage
```

**Optional arguments:**

- `--page` (string) — Console page: dashboard, projects, sessions, settings, usage, org, teams, api-keys, workspaces (default: "dashboard")
- `--project-id` (string) — Project ID (for projects page) (default: "")
- `--session-id` (string) — Session ID (for sessions page) (default: "")
- `--no-browser` (bool) — Don't open the browser automatically (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth serve`

Serve the graph and vault over a local HTTP API

**Examples:**

```bash
memnoth serve --port 3030
```

**Optional arguments:**

- `--port` (integer) — Port to listen on (default: 3030)
- `--host` (string) — Host to bind to (default: "127.0.0.1")
- `--phone` (bool) — Bind to the LAN address with a fresh token and show a phone URL and QR code (default: false)
- `--allow-prompts` (bool) — Let token holders send prompts to the model, with read-only vault and graph tools (default: false)
- `--cors` (bool) — Enable CORS for all origins (default: false)
- `--token` (string) — Bearer token every request must present (default: "")
- `--graph-path` (string) — Path to serve the kg index from (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth batch`

Fan a task out across isolated worktrees

**Examples:**

```bash
memnoth batch "split the migration" --workers 4
```

**Required arguments:**

- `--task` (string) — Task description

**Optional arguments:**

- `--workers` (integer) — Number of workers to spawn (default: 4)
- `--command` (string) — Command to run in each worker (e.g. cargo test) (default: "")
- `--claim-glob` (string) — Path glob for claims (default: "")
- `--claim-ttl` (integer) — Claim TTL in seconds (default: 1800)
- `--workdir` (string) — Working directory relative to worktree root (default: "")
- `--format` (enum) — Output format (default: "text")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth parallel`

Run one command in parallel across worktrees

**Examples:**

```bash
memnoth parallel cargo test
```

**Required arguments:**

- `--command` (string) — Command to execute

**Optional arguments:**

- `--targets` (string) — Target worktree names or branches (empty = all non-main worktrees) (default: "")
- `--args` (string) — Arguments to pass to the command (default: "")
- `--max-concurrent` (integer) — Maximum concurrent executions (default: 4)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth feedback send`

Send feedback to the memnoth team

**Examples:**

```bash
memnoth feedback send "the palette is hard to reach"
```

**Required arguments:**

- `--message` (string) — Feedback message

**Optional arguments:**

- `--category` (string) — Feedback category (default: "general")
- `--include-context` (bool) — Include session/vault context with feedback (default: false)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth watch`

Watch files and reindex incrementally

**Examples:**

```bash
memnoth watch --once
```

**Optional arguments:**

- `--port` (integer) — Port to serve file watch events (optional, for editor integration)
- `--debounce` (integer) — Debounce interval in milliseconds (default: 500)
- `--vault-changes` (bool) — Also watch vault files for changes (default: false)
- `--once` (bool) — Run once and exit (no continuous watch) (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth demo`

Offline vault demo: decision, believed-at, superseded-by, source/commit, both contradiction sides

**Examples:**

```bash
memnoth demo
```

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## PROJECTS

### `memnoth projects list`

List the projects this credential can see

**Examples:**

```bash
memnoth projects list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth projects create`

Create a project

**Examples:**

```bash
memnoth projects create payments
```

**Required arguments:**

- `--name` (string) — Project name

**Optional arguments:**

- `--visibility` (enum) — Who can see it without a grant: org or restricted (default: "org")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth projects rename`

Rename a project

**Examples:**

```bash
memnoth projects rename prj_123 payments-api
```

**Required arguments:**

- `--id` (string) — Project id
- `--name` (string) — The new name

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth projects delete`

Delete a project. Its sessions are kept, unassigned

**Examples:**

```bash
memnoth projects delete prj_123 --yes
```

**Required arguments:**

- `--id` (string) — Project id

**Optional arguments:**

- `--yes` (bool) — Delete without asking for confirmation (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `Cloud`

---

### `memnoth projects use`

File every session from this machine under a project

**Examples:**

```bash
memnoth projects use prj_123
```

**Optional arguments:**

- `--id` (string) — Project id to file sessions under (default: "")
- `--clear` (bool) — Stop filing sessions under a project; they report as unassigned again (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `Cloud`

---

### `memnoth projects unassigned`

List the sessions no project has claimed yet

**Examples:**

```bash
memnoth projects unassigned
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth projects file`

File one already-recorded session under the current project

**Examples:**

```bash
memnoth projects file sess_123
```

**Required arguments:**

- `--session` (string) — Session id, as `mn projects unassigned` prints it

**Optional arguments:**

- `--project` (string) — File into this project instead of the one `mn projects use` stored (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth projects access list`

List a project's grants and each member's effective level

**Examples:**

```bash
memnoth projects access list prj_123
```

**Required arguments:**

- `--id` (string) — Project id, as `mn projects list` reports it

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth projects access grant`

Grant a person or a team one level on a project (exactly one of --user/--team)

**Examples:**

```bash
memnoth projects access grant prj_123 --user user_1 --level developer
```

**Required arguments:**

- `--id` (string) — Project id, as `mn projects list` reports it
- `--level` (string) — Level to grant: viewer, developer or admin

**Optional arguments:**

- `--user` (string) — User id to grant (exactly one of --user/--team) (default: "")
- `--team` (string) — Team id to grant (exactly one of --user/--team) (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth projects access revoke`

Revoke a person's or a team's grant on a project (exactly one of --user/--team)

**Examples:**

```bash
memnoth projects access revoke prj_123 --team team_1
```

**Required arguments:**

- `--id` (string) — Project id, as `mn projects list` reports it

**Optional arguments:**

- `--user` (string) — User id to revoke (exactly one of --user/--team) (default: "")
- `--team` (string) — Team id to revoke (exactly one of --user/--team) (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth projects set-visibility`

Change who can see a project without a grant: org or restricted

**Examples:**

```bash
memnoth projects set-visibility prj_123 restricted
```

**Required arguments:**

- `--id` (string) — Project id, as `mn projects list` reports it
- `--visibility` (string) — New visibility: org or restricted

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

## PROVIDER

### `memnoth connect add`

Add or update a provider configuration

**Examples:**

```bash
memnoth connect add --provider anthropic --model claude-sonnet-4-5
```

**Optional arguments:**

- `--provider` (string) — Provider name (e.g. anthropic, openai, openrouter) (default: "")
- `--api-key` (string) — API key for the provider (default: "")
- `--base-url` (string) — Base URL for the provider (custom endpoints/gateways) (default: "")
- `--model` (string) — Model ID to use with this provider (default: "")
- `--non-interactive` (bool) — Run in non-interactive mode (requires --provider and --api-key) (default: false)

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth connect list`

List configured providers

**Examples:**

```bash
memnoth connect list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth connect remove`

Remove a provider configuration

**Examples:**

```bash
memnoth connect remove openrouter
```

**Required arguments:**

- `--name` (string) — Provider name to remove

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `None`

---

### `memnoth connect test`

Test connection to a provider

**Examples:**

```bash
memnoth connect test
```

**Optional arguments:**

- `--provider` (string) — Provider name to test (defaults to the configured provider) (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## PWD

### `memnoth pwd`

Print this session's working directory, its trust state, and the previous directory

**Examples:**

```bash
memnoth pwd
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## RECAP

### `memnoth recap`

One-line session summary

**Examples:**

```bash
memnoth recap
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## RECEIPT

### `memnoth receipt write`

Measure `HEAD` (or --commit) and write its receipt

**Examples:**

```bash
memnoth receipt write
```

**Optional arguments:**

- `--commit` (string) — Revision to measure, show or verify; defaults to HEAD (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth receipt show`

Print the receipt for a commit

**Examples:**

```bash
memnoth receipt show --commit HEAD~1
```

**Optional arguments:**

- `--commit` (string) — Revision to measure, show or verify; defaults to HEAD (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth receipt verify`

Verify a receipt against the commit it describes

**Examples:**

```bash
memnoth receipt verify
```

**Optional arguments:**

- `--commit` (string) — Revision to measure, show or verify; defaults to HEAD (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## RECEIPTS

### `memnoth receipt`

Show and verify a turn receipt

**Examples:**

```bash
memnoth receipt --verify
```

**Optional arguments:**

- `--turn` (string) — Turn number (default: "last")

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

## REDO

### `memnoth redo`

Redo the last undone turn

**Examples:**

```bash
memnoth redo
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## RENAME

### `memnoth rename`

Rename the current session, keeping its id and path

**Examples:**

```bash
memnoth rename <name>
```

**Required arguments:**

- `--name` (string) — The new session name

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## RETRIEVAL-EXPERIMENTS

### `memnoth retrieval-experiments`

Replay the offline retrieval experiments and print the receipt

**Examples:**

```bash
memnoth retrieval-experiments --arm all
```

**Optional arguments:**

- `--arm` (string) — Arm to replay, or all (default: "all")
- `--fixture` (string) — Fixture to replay: committed, no-held-out or empty (default: "committed")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SANDBOX

### `memnoth sandbox`

Run a command in the sandbox, or set the sandbox up

**Examples:**

```bash
memnoth sandbox setup
```

**Required arguments:**

- `--command` (string) — Subcommand: test <cmd> or setup

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SESSION

### `memnoth session start`

Open a new session

**Examples:**

```bash
memnoth session start --name payments
```

**Optional arguments:**

- `--name` (string) — Session name (default: "session")

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth session resume`

Resume a named session

**Examples:**

```bash
memnoth session resume --name payments
```

**Required arguments:**

- `--name` (string) — Session name to resume

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth session list`

List all sessions

**Aliases:** `ls`

**Examples:**

```bash
memnoth session list
```

**Overlay:** `Picker` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth session status`

Show current session status

**Examples:**

```bash
memnoth session status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth session stop`

Stop the current session

**Examples:**

```bash
memnoth session stop --force
```

**Optional arguments:**

- `--name` (string) — Session name to stop (default: "")
- `--force` (bool) — Force stop without confirmation (default: false)

**Overlay:** `Confirm` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth ask`

Ask one question and print the answer

One provider turn without the screen: the prompt comes from the argument, `-p`, or stdin; output is text, one JSON envelope, or one event per line.

**Examples:**

```bash
memnoth ask "what changed in this repo?"
```

```bash
memnoth printf 'hello\n' | ask --output-format json
```

**Optional arguments:**

- `--prompt` (string) — Prompt; stdin when omitted (default: "")
- `--output-format` (enum) — Output shape: text, json, jsonl (default: "text")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## SIGNATURE

### `memnoth checkpoint`

Snapshot code, conversation, and vault metadata

**Examples:**

```bash
memnoth checkpoint --name pre-change
```

**Optional arguments:**

- `--name` (string) — Checkpoint name (default: "ckpt-auto")

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth delegate`

Delegate a task to a scoped subagent (requires a configured provider)

**Examples:**

```bash
memnoth delegate scout map auth entry points
```

**Required arguments:**

- `--name` (string) — Agent name
- `--task` (string) — Task description

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth receipt`

Show and verify a turn receipt

**Examples:**

```bash
memnoth receipt --verify
```

**Optional arguments:**

- `--turn` (string) — Turn number (default: "last")

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth brief`

Session brief: primary action, pulse facts, quickstart

**Examples:**

```bash
memnoth brief
```

**Overlay:** `Fullscreen` | **Danger:** `Safe` | **Auth:** `None`

---

## SKILL

### `memnoth skills add`

Add a new skill from a SKILL.md file

**Examples:**

```bash
memnoth skill add ./SKILL.md
```

**Required arguments:**

- `--path` (string) — Path to the SKILL.md file to add

**Optional arguments:**

- `--name` (string) — Override the skill name (uses frontmatter name by default) (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth skills list`

List all installed skills

**Examples:**

```bash
memnoth skill list
```

**Optional arguments:**

- `--detail` (bool) — Show detailed information for each skill (default: false)
- `--tag` (string) — Filter by tag (default: "")

**Overlay:** `Picker` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth skills remove`

Remove a skill by name

**Examples:**

```bash
memnoth skill remove deploy-check
```

**Required arguments:**

- `--name` (string) — Name of the skill to remove

**Optional arguments:**

- `--force` (bool) — Force removal without confirmation (default: false)
- `--yes` (bool) — Answer yes without asking (default: false)
- `--dry_run` (bool) — Show what would be removed without removing anything (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `None`

---

### `memnoth skills run`

Run a skill with arguments

**Examples:**

```bash
memnoth skill run deploy-check ENV=staging
```

**Required arguments:**

- `--name` (string) — Name of the skill to run

**Optional arguments:**

- `--args` (string) — KEY=VALUE arguments for the skill (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth skills edit`

Edit a skill's SKILL.md file

**Examples:**

```bash
memnoth skill edit deploy-check
```

**Required arguments:**

- `--name` (string) — Name of the skill to edit

**Optional arguments:**

- `--editor` (string) — Editor to use (defaults to $EDITOR or vi) (default: "")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## SYNC

### `memnoth sync status`

Show the encrypted-sync cursor (org, project, or team scope)

Reads the local encrypted-snapshot cursor. With no scope flag it is the legacy org-wide snapshot; `--project ID` or `--team ID` selects one encrypted project/team namespace and its separate local state directory. This does not read the plaintext `/vault` belief projection (`mn vault sync --project/--team`).

**Examples:**

```bash
memnoth sync status
```

```bash
memnoth sync status --project 4f2a9c10-0000-4000-8000-000000000001
```

```bash
memnoth sync status --team 7c9a1e20-0000-4000-8000-000000000002
```

**Optional arguments:**

- `--project` (string) — Cloud project id: encrypted snapshot namespace for that project (default: "")
- `--team` (string) — Cloud team id: encrypted snapshot namespace for that team (mutually exclusive with --project) (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth sync now`

Pull the newest encrypted manifest, then push this vault

Encrypted whole-vault snapshot sync (`sync restore` decrypts it). With no scope flag it uses the legacy org-wide snapshot; `--project ID` or `--team ID` selects one project/team encrypted namespace, derives a domain-separated key from the recovery phrase, and keeps separate local state under `~/.memnoth/sync/scopes/{project,team}/<id>` while pushing/pulling through the scoped cloud endpoints. This is not the plaintext `/vault` belief projection (`mn vault sync`). The recovery phrase and ciphertext are never logged.

**Examples:**

```bash
memnoth sync now --phrase '…'
```

```bash
memnoth sync now --project 4f2a9c10-0000-4000-8000-000000000001 --phrase '…'
```

```bash
memnoth sync now --team 7c9a1e20-0000-4000-8000-000000000002 --phrase '…'
```

**Optional arguments:**

- `--phrase` (string) — Recovery phrase; falls back to MEMNOTH_SYNC_PHRASE (default: "")
- `--project` (string) — Cloud project id: encrypted snapshot namespace for that project (default: "")
- `--team` (string) — Cloud team id: encrypted snapshot namespace for that team (mutually exclusive with --project) (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth sync pause`

Stop automatic sync; explicit now still works

**Examples:**

```bash
memnoth sync pause
```

**Overlay:** `Confirm` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth sync restore`

Restore this vault from the newest encrypted manifest

Decrypts and installs the newest encrypted whole-vault snapshot for the org (default) or one `--project`/`--team` scope. The scope uses the same domain-separated key and separate local cursor as `sync now`; the plaintext `/vault` belief projection is a different command (`mn vault sync`).

**Examples:**

```bash
memnoth sync restore --phrase '…' --force
```

```bash
memnoth sync restore --project 4f2a9c10-0000-4000-8000-000000000001 --phrase '…'
```

```bash
memnoth sync restore --team 7c9a1e20-0000-4000-8000-000000000002 --phrase '…'
```

**Optional arguments:**

- `--phrase` (string) — Recovery phrase; falls back to MEMNOTH_SYNC_PHRASE (default: "")
- `--force` (bool) — Replace a vault that exists locally (default: false)
- `--project` (string) — Cloud project id: encrypted snapshot namespace for that project (default: "")
- `--team` (string) — Cloud team id: encrypted snapshot namespace for that team (mutually exclusive with --project) (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

## SYNC-CONFLICTS

### `memnoth sync-conflicts`

Merge offline and incoming sync logs into a conflict receipt

**Examples:**

```bash
memnoth sync-conflicts --offline offline.json --incoming incoming.json
```

**Optional arguments:**

- `--offline` (string) — JSON file with the offline log; empty when omitted (default: "")
- `--incoming` (string) — JSON file with the incoming log; empty when omitted (default: "")
- `--key` (string) — Report only this belief key; repeat for more than one (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEAM

### `memnoth team`

Local-only team surface on this machine

**Examples:**

```bash
memnoth team
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth team namespace`

Vault namespaces that exist on this machine

**Examples:**

```bash
memnoth team namespace
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth team inbox`

Local proposal review inbox on this machine

**Examples:**

```bash
memnoth team inbox
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth team attribution`

Attribution recorded on this machine

**Examples:**

```bash
memnoth team attribution
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth team memory`

Team memory status on this machine: not available

**Examples:**

```bash
memnoth team memory
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEAM-CONTEXT-SEARCH

### `memnoth team-context-search`

Search team context across supplied rows, with a per-repo receipt for every row

**Examples:**

```bash
memnoth team-context-search exponential backoff --row repo-api=retry policy uses exponential backoff
```

**Required arguments:**

- `--query` (array) — The org-wide question

**Optional arguments:**

- `--row` (array) — One index row as SOURCE=CONTENT; repeat per repository in scope

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## TEAM-PACK

### `memnoth team-pack`

Build, preview or apply a team context pack

Build validates a pack manifest and returns its canonical hash. Preview trims for one viewer and returns counts by reason only. Apply plans first and is a dry run unless --apply is given.

**Examples:**

```bash
memnoth team-pack build --name cohort --owner owner-1
```

```bash
memnoth team-pack preview --pack <JSON>
```

```bash
memnoth team-pack apply --pack <JSON> --vault <PATH>
```

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## TEAMS

### `memnoth teams join`

Accept an invite code and join an organization

**Examples:**

```bash
memnoth teams join ABCD-EFGH
```

**Required arguments:**

- `--code` (string) — The invite code (XXXX-XXXX format, hyphen optional)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams list`

List the org's teams

**Examples:**

```bash
memnoth teams list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth teams create`

Create a team inside the org

**Examples:**

```bash
memnoth teams create platform
```

**Required arguments:**

- `--name` (string) — Team name

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams members`

Show one team: its people and the projects it reaches

**Examples:**

```bash
memnoth teams members team_1
```

**Required arguments:**

- `--id` (string) — Team id, as `mn teams list` reports it

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth teams rename`

Rename a team you manage

**Examples:**

```bash
memnoth teams rename team_1 platform-infra
```

**Required arguments:**

- `--id` (string) — Team id, as `mn teams list` reports it
- `--name` (string) — The new name

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams delete`

Delete a team you manage; its projects are untouched

**Examples:**

```bash
memnoth teams delete team_1 --yes
```

**Required arguments:**

- `--id` (string) — Team id, as `mn teams list` reports it

**Optional arguments:**

- `--yes` (bool) — Delete without asking for confirmation (default: false)
- `--dry_run` (bool) — Report what would be deleted; write nothing (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `Cloud`

---

### `memnoth teams add-member`

Add an existing org account to a team by email

**Examples:**

```bash
memnoth teams add-member team_1 new@example.com
```

**Required arguments:**

- `--id` (string) — Team id, as `mn teams list` reports it
- `--email` (string) — Email of an account that is already a member of the org

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams remove-member`

Remove a member from a team by user id

**Examples:**

```bash
memnoth teams remove-member team_1 user_1 --yes
```

**Required arguments:**

- `--id` (string) — Team id, as `mn teams list` reports it
- `--user-id` (string) — User id of the member to remove, as `mn teams members` reports it

**Optional arguments:**

- `--yes` (bool) — Remove without asking for confirmation (default: false)
- `--dry_run` (bool) — Report who would be removed; write nothing (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `Cloud`

---

### `memnoth teams claim`

Claim a task from the shared board

**Examples:**

```bash
memnoth teams claim task_1
```

**Required arguments:**

- `--task-id` (string) — The task ID to claim

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams release`

Release a claimed task

**Examples:**

```bash
memnoth teams release task_1
```

**Required arguments:**

- `--task-id` (string) — The task ID to release

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams tasks`

List tasks on the shared board

**Examples:**

```bash
memnoth teams tasks --pending
```

**Optional arguments:**

- `--pending` (bool) — Show only pending tasks (default: false)
- `--in-progress` (bool) — Show only in-progress tasks (default: false)
- `--done` (bool) — Show only done tasks (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth teams inbox`

Show messages in your inbox

**Examples:**

```bash
memnoth teams inbox
```

**Optional arguments:**

- `--broadcast` (bool) — Include broadcast messages (default: false)
- `--ack` (bool) — Acknowledge all messages after reading (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth teams presence`

Show team presence (active sessions)

**Examples:**

```bash
memnoth teams presence
```

**Optional arguments:**

- `--stale` (bool) — Show stale sessions only (default: false)
- `--sync` (bool) — Check cloud identity reachability; presence stays local (default: false)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

### `memnoth teams lock`

Lock a file path for exclusive editing

**Examples:**

```bash
memnoth teams lock src/pay/**
```

**Required arguments:**

- `--path` (string) — The file path glob to lock

**Optional arguments:**

- `--ttl` (integer) — TTL in seconds (default: 1800 = 30 min) (default: 1800)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams handoff`

Hand off a task to another team member

**Examples:**

```bash
memnoth teams handoff task_1 sam
```

**Required arguments:**

- `--task-id` (string) — The task ID to hand off
- `--target` (string) — The target session/user to hand off to

**Optional arguments:**

- `--message` (string) — Message to include with handoff (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams review`

Request a review for a task

**Examples:**

```bash
memnoth teams review task_1 sam
```

**Required arguments:**

- `--task-id` (string) — The task ID to request review for
- `--reviewer` (string) — The reviewer session/user

**Optional arguments:**

- `--message` (string) — Review message (default: "")

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth teams audit`

Run an audit of team activity

**Examples:**

```bash
memnoth teams audit --range 7d
```

**Optional arguments:**

- `--range` (string) — Time range for audit (e.g. 24h, 7d, 30d) (default: "24h")
- `--session` (string) — Filter by session ID (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Cloud`

---

## TRUST

### `memnoth trust`

Trust: list trusted folders, or forget one

**Examples:**

```bash
memnoth trust list
```

**Optional arguments:**

- `--action` (string) — Subcommand: list or forget <path>

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## UI

### `memnoth set-theme`

Set UI theme

**Examples:**

```bash
memnoth set-theme catppuccin-mocha
```

```bash
memnoth set-theme high-contrast
```

**Required arguments:**

- `--theme` (enum) — Palette id or label (see /theme); aliases: default, high-contrast, no-color

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth set-screen-reader`

Set screen reader mode

**Examples:**

```bash
memnoth set-screen-reader plain
```

**Required arguments:**

- `--mode` (enum) — Mode: off or plain

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

## UNDO

### `memnoth undo`

Undo the last turn (conversation only)

**Examples:**

```bash
memnoth undo
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## VAULT

### `memnoth vault init`

Create the vault (idempotent; safe to run once per machine)

**Examples:**

```bash
memnoth vault init
```

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth vault status`

What the vault holds now: namespaces, counts, path, size

**Examples:**

```bash
memnoth vault status
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth vault sync`

Sync local beliefs with the console /vault or team projection

Push local vault observations into the plaintext belief projection shown at the console `/vault` page (or one team's plaintext team projection with `--team`) and pull new or edited beliefs back. This is not the encrypted whole-vault snapshot (`sync now` / `sync restore` with a recovery phrase). `--project` and `--team` are mutually exclusive: `--project` scopes to a cloud project, while `--team` tags pushed observations with that team id and pulls only that team's beliefs. With neither flag the sync is org-wide (project views in the console filter by project and may hide org-wide rows). `--dry-run` previews pushes and pulls without writing to cloud or local vault. Requires an account credential, never deletes local data, and reports the active org, resolved scope, pushed, duplicate, skipped, and retracted counts.

**Examples:**

```bash
memnoth vault sync
```

```bash
memnoth vault sync --project 4f2a9c10-0000-4000-8000-000000000001
```

```bash
memnoth vault sync --team 7c9d1e20-0000-4000-8000-000000000002
```

```bash
memnoth vault sync --dry-run
```

**Optional arguments:**

- `--project` (string) — Cloud project id to scope the synced beliefs to (default: selected project) (default: "")
- `--team` (string) — Cloud team id to scope the synced beliefs to (mutually exclusive with --project) (default: "")
- `--dry_run` (bool) — Preview what would be pushed and pulled without writing to cloud or local vault (default: false)

**Overlay:** `None` | **Danger:** `CloudWrite` | **Auth:** `Cloud`

---

### `memnoth vault remember`

Record a fact, decision, lesson, gotcha, or correction

**Examples:**

```bash
memnoth vault remember PaymentRetrier --kind decision --confidence 0.9 -- retries capped at 3
```

**Required arguments:**

- `--name` (string) — Entity the fact is about
- `--text` (array) — The fact itself

**Optional arguments:**

- `--kind` (enum) — Observation kind (default: "fact")
- `--confidence` (string) — Confidence, 0.0–1.0 (default: "0.9")
- `--entity_kind` (string) — Entity kind when created (default: "concept")

**Overlay:** `Confirm` | **Danger:** `LocalWrite` | **Auth:** `Session`

---

### `memnoth vault recall`

Search the vault (FTS + graph, temporal windows understood)

**Examples:**

```bash
memnoth vault recall retries --limit 20
```

**Required arguments:**

- `--query` (string) — What to look for

**Optional arguments:**

- `--limit` (integer) — How many entities to return (default: 10)
- `--at` (string) — Answer as of this instant instead of now (default: "")

**Overlay:** `Picker` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth vault asof`

What the vault believed at an instant

**Examples:**

```bash
memnoth vault asof --at 2026-09-01
```

**Optional arguments:**

- `--at` (string) — The instant to reconstruct (RFC 3339, date, or epoch ms) (default: "")
- `--name` (string) — Restrict to one entity (default: "")
- `--limit` (integer) — Maximum entities when no --name (default: 200)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth vault history`

Every version of one entity, with the reasons they changed

**Examples:**

```bash
memnoth vault history auth
```

**Required arguments:**

- `--name` (string) — Entity name

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth vault affected`

Commits and chats that mention a belief while an old version stood

**Examples:**

```bash
memnoth vault affected auth --term session_ttl
```

**Required arguments:**

- `--name` (string) — Entity name

**Optional arguments:**

- `--term` (string) — Another word to search for (default: "")
- `--limit` (integer) — Maximum rows to print per version (default: 20)

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

### `memnoth vault contradictions`

Beliefs explicitly contradicted, both sources kept

**Examples:**

```bash
memnoth vault contradictions
```

```bash
memnoth vault contradictions --name auth
```

**Optional arguments:**

- `--name` (string) — Restrict to one entity (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `Session`

---

## WATCHDOG

### `memnoth watchdog`

Propose-only watchdog evaluation of watch signals

Reads signals (and any existing proposal pool) from a JSON file, runs one evaluate-only sweep at the given precision floor, and returns the receipt. No proposal is accepted, dismissed or executed.

**Examples:**

```bash
memnoth watchdog --id vault-rot --precision-floor medium --input signals.json
```

**Optional arguments:**

- `--id` (string) — Identity of the watchdog contract being evaluated (default: "watchdog")
- `--precision_floor` (enum) — Precision bar for admitting a new proposal (default: "medium")
- `--input` (string) — JSON file with a signals array, or signals plus existing proposals (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

## WORKTREE

### `memnoth worktree create`

Create a new worktree

**Examples:**

```bash
memnoth worktree create spike --branch spike
```

**Required arguments:**

- `--name` (string) — Worktree name (directory name under .memnoth/worktrees/)

**Optional arguments:**

- `--branch` (string) — Branch to create/check out in the worktree (default: "")
- `--base` (string) — Base branch/commit to create from (default: "HEAD")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth worktree list`

List all worktrees

**Examples:**

```bash
memnoth worktree list
```

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

### `memnoth worktree clean`

Remove a worktree

**Examples:**

```bash
memnoth worktree clean spike
```

**Required arguments:**

- `--name` (string) — Worktree name to remove

**Optional arguments:**

- `--force` (bool) — Force removal even with uncommitted changes (default: false)
- `--yes` (bool) — Answer yes without asking (default: false)
- `--dry_run` (bool) — Show what would be removed without removing anything (default: false)

**Overlay:** `Confirm` | **Danger:** `Destructive` | **Auth:** `None`

---

### `memnoth worktree finish`

End a run: clean its worktree on success, keep it on failure

**Examples:**

```bash
memnoth worktree finish run-42 --outcome failed
```

**Required arguments:**

- `--run_id` (string) — Run id (the worktree directory name)

**Optional arguments:**

- `--outcome` (string) — success or failed (default: "success")

**Overlay:** `None` | **Danger:** `LocalWrite` | **Auth:** `None`

---

### `memnoth worktree diff`

Diff between worktrees

**Examples:**

```bash
memnoth worktree diff main spike
```

**Required arguments:**

- `--from` (string) — Source worktree/branch name

**Optional arguments:**

- `--to` (string) — Target worktree/branch name (default: "")
- `--paths` (string) — Paths to limit the diff to (default: "")

**Overlay:** `None` | **Danger:** `Safe` | **Auth:** `None`

---

